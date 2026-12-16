//! FOLLOW(k) computation.
//!
//! For each occurrence of a non-terminal B in a production
//!
//! ```text
//! S: alpha B beta
//! ```
//!
//! the equation `FOLLOW_pos(B) = FIRST_k(beta) o FOLLOW(S)` holds; the
//! iteration unions the right-hand sides into the non-terminals' FOLLOW
//! sets until a fixed point is reached. The start symbol's FOLLOW set is
//! seeded with the end-of-input marker.
//!
//! The suffix `beta` is precompiled into a k-tuple set (its FIRST(k) set)
//! once, so each iteration step only does one k-concatenation (or a plain
//! union when the suffix is empty or k-complete).
//!
//! This is a port of parol's optimized FOLLOW(k) analysis, simplified for
//! prl's index-based `Cfg` (no terminal/non-terminal index functions, no
//! FIRST/FOLLOW caches, no profiling).

use log::{debug, trace};
use rustc_hash::FxHashMap;

use super::first::FirstSet;
use super::k_tuples::KTuples;
use super::MAX_K;
use crate::grammar::{Cfg, NonTerminalIndex, Pos, ProductionIndex, Symbol, TerminalIndex};

/// The FOLLOW(k) sets for all non-terminals, in non-terminal-index order.
#[derive(Debug, Clone)]
pub struct FollowSet {
    /// The FOLLOW sets, i.e. k-tuple sets for each non-terminal.
    pub non_terminals: Vec<KTuples>,
}

impl FollowSet {
    /// Creates a new instance from a vector of FOLLOW sets.
    pub fn new(non_terminals: Vec<KTuples>) -> Self {
        Self { non_terminals }
    }

    /// Returns true if no FOLLOW sets have been computed.
    pub fn is_empty(&self) -> bool {
        self.non_terminals.is_empty()
    }
}

/// Maps each non-terminal occurrence (a [`Pos`] within a production) to its
/// FOLLOW(k) set. This is what the lookahead DFA and the parser generation
/// consume.
pub type ResultMap = FxHashMap<Pos, KTuples>;

/// The precompiled suffix of a FOLLOW equation.
#[derive(Clone)]
enum SuffixKind {
    /// The suffix is empty: `pos_result = FOLLOW(source)`.
    Epsilon,
    /// The suffix FIRST set is k-complete: `pos_result` is the suffix set
    /// alone -- FOLLOW(source) cannot contribute terminals within k.
    Complete(KTuples),
    /// General suffix: `pos_result = suffix FIRST k-concatenated with FOLLOW(source)`.
    General(KTuples),
}

/// One equation of the FOLLOW(k) system: one per non-terminal occurrence.
struct FollowEquation {
    /// The position of the non-terminal occurrence.
    pos: Pos,
    /// The non-terminal appearing at this position (the equation's target).
    target: NonTerminalIndex,
    /// The LHS non-terminal of the production containing this position
    /// (the equation's source).
    source: NonTerminalIndex,
    /// The precompiled suffix after the occurrence.
    suffix: SuffixKind,
    /// Version of `source`'s set at which this equation was last evaluated;
    /// if unchanged the evaluation would be a no-op and is skipped.
    seen_version: u64,
}

/// One part of a production's RHS: a run of consecutive terminals or a
/// single non-terminal.
enum Run {
    Terminals(Vec<TerminalIndex>),
    NonTerminal(NonTerminalIndex),
}

/// Unions `source`'s FOLLOW set into `target`'s with a single mutable
/// borrow of the slice (the two sets may be the same entry's neighbors).
#[inline]
fn union_distinct(non_terminals: &mut [KTuples], target: usize, source: usize) -> bool {
    debug_assert_ne!(target, source);
    if target < source {
        let (left, right) = non_terminals.split_at_mut(source);
        left[target].union_in_place(&right[0])
    } else {
        let (left, right) = non_terminals.split_at_mut(target);
        right[0].union_in_place(&left[source])
    }
}

/// Compiles the FOLLOW(k) equation system: one equation per non-terminal
/// occurrence in all productions.
///
/// Each equation's suffix is precomputed from the FIRST(k) sets of the
/// non-terminals in the suffix (and the terminal runs), so the iteration
/// itself only performs unions and at most one k-concatenation per step.
fn build_equations(
    cfg: &Cfg,
    first: &FirstSet,
    k: usize,
    max_terminal_index: usize,
) -> Vec<FollowEquation> {
    let mut es = Vec::new();

    for (prod_num, pr) in cfg.productions.iter().enumerate() {
        // Split the RHS into runs of terminals and single non-terminals.
        // `sy_index` follows the Pos convention: it is the index of the
        // RHS symbol plus one.
        let mut parts: Vec<(u16, Run)> = Vec::with_capacity(pr.rhs.len());
        for (i, s) in pr.rhs.iter().enumerate() {
            let sy_index = (i + 1) as u16;
            match *s {
                Symbol::NonTerminal(nt_idx) => parts.push((sy_index, Run::NonTerminal(nt_idx))),
                Symbol::Terminal(t_idx) => {
                    // Stack terminals as long as possible.
                    if let Some((_, Run::Terminals(run))) = parts.last_mut() {
                        run.push(t_idx);
                    } else {
                        parts.push((sy_index, Run::Terminals(vec![t_idx])));
                    }
                }
                Symbol::Epsilon => {
                    panic!("epsilon symbol in production rhs; empty rhs denotes epsilon")
                }
            }
        }

        // For each non-terminal of the production, create an equation with
        // the remaining parts as its suffix.
        for (part_index, (symbol_index, part)) in parts.iter().enumerate() {
            if let Run::NonTerminal(nt_at_position) = part {
                let remaining = &parts[part_index + 1..];
                let suffix = if remaining.is_empty() {
                    SuffixKind::Epsilon
                } else {
                    let mut suffix_first = KTuples::epsilon(k, max_terminal_index);
                    for (_, run) in remaining {
                        match run {
                            Run::Terminals(terminals) => {
                                let domain = KTuples::from_terminal_indices(
                                    k,
                                    max_terminal_index,
                                    terminals,
                                );
                                suffix_first = suffix_first.k_concat(&domain, k);
                            }
                            Run::NonTerminal(nt_index) => {
                                debug_assert!((*nt_index as usize) < first.non_terminals.len());
                                suffix_first = suffix_first
                                    .k_concat(&first.non_terminals[*nt_index as usize], k);
                            }
                        }
                    }
                    if suffix_first.is_k_complete() {
                        SuffixKind::Complete(suffix_first)
                    } else {
                        SuffixKind::General(suffix_first)
                    }
                };

                es.push(FollowEquation {
                    pos: Pos::new(prod_num as ProductionIndex, *symbol_index),
                    target: *nt_at_position,
                    source: pr.lhs,
                    suffix,
                    seen_version: u64::MAX,
                });
            }
        }
    }

    es
}

/// Computes the FOLLOW(k) sets for all non-terminals of the given grammar.
///
/// # Arguments
///
/// * `cfg` -- the grammar to analyze
/// * `k` -- the lookahead size, in `1..=MAX_K`
/// * `first` -- the FIRST(k) sets computed by [`first_k`](super::first_k)
///
/// # Returns
///
/// A tuple of the position-keyed [`ResultMap`] and the per-non-terminal
/// [`FollowSet`].
///
/// # Panics
///
/// Panics if `k` is not in `1..=MAX_K`.
pub fn follow_k(cfg: &Cfg, k: usize, first: &FirstSet) -> (ResultMap, FollowSet) {
    follow_k_seeded(cfg, k, first, None)
}

/// [`follow_k`] with an optional warm start: the seed set (typically the
/// FOLLOW sets of level `k - 1`, truncated via [`KTuples::set_k`]) is unioned
/// into the initial state. Iteration only grows the sets, so starting below
/// or at the fixed point changes nothing about the result — it only cuts
/// away the passes needed to rebuild structure the previous level already
/// established.
pub fn follow_k_seeded(
    cfg: &Cfg,
    k: usize,
    first: &FirstSet,
    seed: Option<&[KTuples]>,
) -> (ResultMap, FollowSet) {
    assert!(
        (1..=MAX_K).contains(&k),
        "lookahead size k must be in 1..={MAX_K}, got {k}"
    );

    // prl's terminal array holds all terminals (reserved + user), so its
    // length is the maximum terminal index plus one.
    let max_terminal_index = cfg.terminals.len();

    let mut equation_system = build_equations(cfg, first, k, max_terminal_index);

    trace!(
        "follow_k k={k}: {} equations, starting",
        equation_system.len()
    );

    // Seed the start symbol's FOLLOW set with the end-of-input marker; all
    // others start empty (or warm-started from a previous level — its seed
    // for the start symbol already carries the marker). The iteration is
    // monotone (sets only grow), so it terminates.
    let mut non_terminals: Vec<KTuples> = (0..cfg.nonterminals.len())
        .map(|nt_idx| match seed {
            Some(seeded) if seeded.len() == cfg.nonterminals.len() => seeded[nt_idx].clone(),
            None if nt_idx == cfg.start as usize => KTuples::end(k, max_terminal_index),
            _ => KTuples::new(k, max_terminal_index),
        })
        .collect();

    // Change counter per non-terminal; equations skip evaluation while their
    // source has not changed since they last ran.
    let mut versions: Vec<u64> = vec![0; cfg.nonterminals.len()];

    let mut pass: u64 = 0;
    let start_at = std::time::Instant::now();

    loop {
        let mut changed = false;

        for equation in equation_system.iter_mut() {
            let source = equation.source as usize;
            if versions[source] == equation.seen_version && equation.seen_version != u64::MAX {
                // Source unchanged since last evaluation: the union below
                // would be a no-op.
                continue;
            }
            equation.seen_version = versions[source];

            match &equation.suffix {
                SuffixKind::Complete(suffix_first) => {
                    let target = equation.target as usize;
                    if non_terminals[target].union_in_place(suffix_first) {
                        changed = true;
                        versions[target] += 1;
                    }
                }
                SuffixKind::Epsilon => {
                    // The suffix is empty: FOLLOW(target) grows by
                    // FOLLOW(source). Self-referential positions are
                    // skipped (unioning a set into itself changes nothing).
                    if equation.source == equation.target {
                        continue;
                    }
                    let target = equation.target as usize;
                    let updated = union_distinct(&mut non_terminals, target, source);
                    if updated {
                        changed = true;
                        versions[target] += 1;
                    }
                }
                SuffixKind::General(suffix_first) => {
                    let pos_result = suffix_first.clone().k_concat(&non_terminals[source], k);
                    let target = equation.target as usize;
                    if non_terminals[target].union_in_place(&pos_result) {
                        changed = true;
                        versions[target] += 1;
                    }
                }
            }
        }

        pass += 1;
        // Throttled so that even pathological grammars cannot flood the log
        // with per-pass lines.
        if pass <= 32 || pass.is_multiple_of(64) {
            trace!(
                "follow_k k={k}: pass {pass}, equations {}, {:.0} ms cumulative",
                equation_system.len(),
                start_at.elapsed().as_secs_f64() * 1000.0
            );
        }

        if !changed {
            break;
        }
    }

    let total_tuples: usize = non_terminals.iter().map(|s| s.len()).sum();
    debug!(
        "follow_k k={k}: converged after {pass} passes in {:.0} ms, {} tuples total",
        start_at.elapsed().as_secs_f64() * 1000.0,
        total_tuples
    );

    // Construct the final ResultMap once after convergence.
    let mut result_map =
        ResultMap::with_capacity_and_hasher(equation_system.len(), rustc_hash::FxBuildHasher);

    for equation in equation_system.iter() {
        let pos_result = match &equation.suffix {
            SuffixKind::Complete(suffix_first) => suffix_first.clone(),
            SuffixKind::Epsilon => non_terminals[equation.source as usize].clone(),
            SuffixKind::General(suffix_first) => suffix_first
                .clone()
                .k_concat(&non_terminals[equation.source as usize], k),
        };
        result_map.insert(equation.pos, pos_result);
    }

    (result_map, FollowSet { non_terminals })
}
