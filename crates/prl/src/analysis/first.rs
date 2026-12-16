//! FIRST(k) computation.
//!
//! FIRST(k) maps each production (and, by union, each non-terminal) to the
//! set of terminal strings of length at most `k` that can start a string
//! derived from it, including the epsilon tuple when the production can
//! derive the empty string.
//!
//! The computation is a monotone Kleene iteration over an equation system
//! compiled from the [`Cfg`]: one equation per production, where runs of
//! consecutive terminals form a pre-built terminal-set part and each
//! non-terminal references the current FIRST set of that non-terminal. The
//! iteration starts from empty sets and grows until a fixed point is reached.
//!
//! This is a port of parol's optimized FIRST(k) analysis, simplified for
//! prl's index-based `Cfg` (no terminal/non-terminal index functions, no
//! FIRST(k-1) cache).

use super::k_tuples::KTuples;
use super::MAX_K;
use crate::grammar::{Cfg, NonTerminalIndex, Symbol, TerminalIndex};

/// The FIRST(k) sets for all productions and non-terminals of a grammar.
#[derive(Debug, Clone)]
pub struct FirstSet {
    /// FIRST sets of the productions, in production-index order.
    ///
    /// These are intermediate results: each production of a non-terminal
    /// contributes to the non-terminal's FIRST set, which is collected in
    /// `non_terminals`.
    pub productions: Vec<KTuples>,
    /// FIRST sets of the non-terminals, in non-terminal-index order.
    pub non_terminals: Vec<KTuples>,
}

impl FirstSet {
    /// Returns true if no FIRST sets have been computed.
    pub fn is_empty(&self) -> bool {
        self.productions.is_empty() && self.non_terminals.is_empty()
    }
}

/// One part of a production equation: either a set of terminal strings (a
/// run of consecutive terminals) or a non-terminal's FIRST set.
#[derive(Clone)]
enum ProductionPart {
    TerminalSet(KTuples),
    NonTerminal(NonTerminalIndex),
}

/// The equation system for the FIRST(k) calculation: one equation (a list of
/// parts) per production, in production-index order.
type EquationSystem = Vec<Vec<ProductionPart>>;

/// Evaluates one equation with the given (current) non-terminal FIRST sets.
fn evaluate_equation(
    equation: &[ProductionPart],
    non_terminals: &[KTuples],
    epsilon_set: &KTuples,
    k: usize,
) -> KTuples {
    let mut parts = equation.iter();
    let mut r = match parts.next() {
        None => epsilon_set.clone(),
        Some(ProductionPart::TerminalSet(ts)) => ts.clone(),
        Some(ProductionPart::NonTerminal(src_nt)) => {
            debug_assert!((*src_nt as usize) < non_terminals.len());
            non_terminals[*src_nt as usize].clone()
        }
    };

    // k-complete prefixes already determine the FIRST(k) set: no further
    // part can contribute terminals.
    if !r.is_k_complete() {
        for part in parts {
            r = match part {
                ProductionPart::TerminalSet(ts) => r.k_concat(ts, k),
                ProductionPart::NonTerminal(src_nt) => {
                    debug_assert!((*src_nt as usize) < non_terminals.len());
                    r.k_concat(&non_terminals[*src_nt as usize], k)
                }
            };
            if r.is_k_complete() {
                break;
            }
        }
    }

    r
}

/// Compiles a production's right-hand side into equation parts.
///
/// Runs of consecutive terminals become a single terminal-set part (a tuple
/// of the run's terminal indices, truncated to `k`); each non-terminal
/// becomes a reference to its index. An empty RHS yields an empty equation,
/// which evaluates to the epsilon set.
fn compile_production_equation(
    rhs: &[Symbol],
    k: usize,
    max_terminal_index: usize,
) -> Vec<ProductionPart> {
    let mut equation = Vec::with_capacity(rhs.len());
    let mut terminal_run: Vec<TerminalIndex> = Vec::new();

    for symbol in rhs {
        match *symbol {
            Symbol::Terminal(t_idx) => terminal_run.push(t_idx),
            Symbol::NonTerminal(nt_idx) => {
                if !terminal_run.is_empty() {
                    equation.push(ProductionPart::TerminalSet(KTuples::from_terminal_indices(
                        k,
                        max_terminal_index,
                        &terminal_run,
                    )));
                    terminal_run.clear();
                }
                equation.push(ProductionPart::NonTerminal(nt_idx));
            }
            Symbol::Epsilon => {
                panic!("epsilon symbol in production rhs; empty rhs denotes epsilon")
            }
        }
    }
    if !terminal_run.is_empty() {
        equation.push(ProductionPart::TerminalSet(KTuples::from_terminal_indices(
            k,
            max_terminal_index,
            &terminal_run,
        )));
    }
    equation
}

/// Computes the FIRST(k) sets for all productions and non-terminals of the
/// given grammar.
///
/// The indices in the returned vectors correspond to the production and
/// non-terminal indices of the [`Cfg`].
///
/// # Panics
///
/// Panics if `k` is not in `1..=MAX_K`.
pub fn first_k(cfg: &Cfg, k: usize) -> FirstSet {
    first_k_seeded(cfg, k, None)
}

/// [`first_k`] with an optional warm start: the seed (typically the FIRST(k-1)
/// non-terminal sets, re-derived for lookahead `k` via [`KTuples::set_k`]) is
/// used as the iteration's starting state. Every tuple in it is a member of
/// FIRST(k) as well — strings of length <= k-1 are also strings of length <= k
/// — so seeding below (or at) the fixed point leaves the result unchanged; it
/// only removes the passes a cold start needs to rebuild that structure.
///
/// # Panics
///
/// Panics if `k` is not in `1..=MAX_K`, or if the seed length does not match
/// the grammar's non-terminal count.
pub fn first_k_seeded(cfg: &Cfg, k: usize, seed: Option<&[KTuples]>) -> FirstSet {
    assert!(
        (1..=MAX_K).contains(&k),
        "lookahead size k must be in 1..={MAX_K}, got {k}"
    );

    let nt_count = cfg.nonterminals.len();
    // prl's terminal array holds all terminals (reserved + user), so its
    // length is the maximum terminal index plus one.
    let max_terminal_index = cfg.terminals.len();

    let equation_system: EquationSystem = cfg
        .productions
        .iter()
        .map(|pr| compile_production_equation(&pr.rhs, k, max_terminal_index))
        .collect();

    let empty_set = KTuples::new(k, max_terminal_index);
    let epsilon_set = KTuples::epsilon(k, max_terminal_index);

    let mut current_non_terminals: Vec<KTuples> = match seed {
        Some(seeded) => {
            assert_eq!(seeded.len(), nt_count, "FIRST seed size mismatch");
            seeded.to_vec()
        }
        None => vec![empty_set.clone(); nt_count],
    };
    let mut next_non_terminals: Vec<KTuples> = vec![empty_set; nt_count];

    loop {
        for (equation, pr) in equation_system.iter().zip(cfg.productions.iter()) {
            let lhs = pr.lhs as usize;
            debug_assert!(lhs < next_non_terminals.len());
            if equation.len() == 1 {
                // Single-part shortcut: union the part directly.
                match &equation[0] {
                    ProductionPart::TerminalSet(ts) => {
                        next_non_terminals[lhs].union_in_place(ts);
                    }
                    ProductionPart::NonTerminal(src_nt) => {
                        debug_assert!((*src_nt as usize) < current_non_terminals.len());
                        next_non_terminals[lhs]
                            .union_in_place(&current_non_terminals[*src_nt as usize]);
                    }
                }
            } else {
                let r = evaluate_equation(equation, &current_non_terminals, &epsilon_set, k);
                next_non_terminals[lhs].union_in_place(&r);
            }
        }

        if next_non_terminals == current_non_terminals {
            break;
        }

        std::mem::swap(&mut current_non_terminals, &mut next_non_terminals);
        for nt in &mut next_non_terminals {
            nt.clear();
        }
    }

    // Single final pass to construct the per-production FIRST sets.
    let productions: Vec<KTuples> = equation_system
        .iter()
        .map(|equation| evaluate_equation(equation, &next_non_terminals, &epsilon_set, k))
        .collect();

    FirstSet {
        productions,
        non_terminals: next_non_terminals,
    }
}
