//! Production decisions: the minimum lookahead `k` per non-terminal and
//! the lookahead DFAs built from it.
//!
//! A non-terminal is *decidable* with lookahead `k` when, for each pair of
//! its productions, the lookahead k-tuples (FIRST_k of the right-hand side
//! concatenated with FOLLOW_k of the non-terminal) are pairwise disjoint:
//! the parser can then choose the production unambiguously from at most
//! `k` tokens. `calculate_lookahead_dfas` builds one DFA per non-terminal
//! and detects ambiguous production prediction as a conflict.
//!
//! This is a port of parol's `analysis/k_decision.rs`. parol carries
//! per-k FIRST/FOLLOW caches inside the module (`Rc<RefCell<...>>`); prl
//! instead precomputes all k = 1..=max_k sets once in [`KSets`] and passes
//! them in, which is simpler and just as fast for the generator's usage.

use std::collections::BTreeMap;

use anyhow::{bail, Result};

use super::first_k;
use super::follow_k;
use super::k_tuples::KTuples;
use super::lookahead_dfa::LookaheadDFA;
use super::MAX_K;
use crate::grammar::{Cfg, NonTerminalIndex, ProductionIndex};

/// FIRST(k) and FOLLOW(k) sets precomputed for all `k = 1..=max_k`.
#[derive(Debug, Clone)]
pub struct KSets {
    first: Vec<super::FirstSet>,
    follow: Vec<super::FollowSet>,
}

impl KSets {
    /// Computes FIRST(k) and FOLLOW(k) for all k = 1..=max_k.
    pub fn new(cfg: &Cfg, max_k: usize) -> Self {
        assert!(!cfg.nonterminals.is_empty(), "grammar has no non-terminals");
        assert!(
            (1..=MAX_K).contains(&max_k),
            "max_k must be in 1..={MAX_K}, got {max_k}"
        );
        let mut first = Vec::with_capacity(max_k);
        let mut follow = Vec::with_capacity(max_k);
        for k in 1..=max_k {
            let f = first_k(cfg, k);
            let (_, fl) = follow_k(cfg, k, &f);
            first.push(f);
            follow.push(fl);
        }
        Self { first, follow }
    }

    /// The FIRST(k) sets, for `k` in `1..=max_k`.
    pub fn first(&self, k: usize) -> &super::FirstSet {
        &self.first[k - 1]
    }

    /// The FOLLOW(k) sets, for `k` in `1..=max_k`.
    pub fn follow(&self, k: usize) -> &super::FollowSet {
        &self.follow[k - 1]
    }
}

/// The indices of all productions with the given left-hand side, in
/// production-index order. (parol: `Cfg::matching_productions`.)
fn matching_productions(cfg: &Cfg, nt: NonTerminalIndex) -> Vec<ProductionIndex> {
    cfg.productions
        .iter()
        .enumerate()
        .filter(|(_, pr)| pr.lhs == nt)
        .map(|(i, _)| i as ProductionIndex)
        .collect()
}

/// Returns the smallest `k` (1..=max_k) with which the productions of the
/// non-terminal `nt` are pairwise distinguishable, or an error if no such
/// `k` exists within the limit. Returns 0 when the non-terminal has a
/// single production (no decision needed).
pub fn decidable(cfg: &Cfg, nt: NonTerminalIndex, max_k: usize, sets: &KSets) -> Result<usize> {
    let productions = matching_productions(cfg, nt);
    if productions.is_empty() {
        bail!(
            "non-terminal {} isn't part of the grammar",
            cfg.nonterminals[nt as usize].name
        );
    }
    if productions.len() == 1 {
        return Ok(0);
    }
    let nt_name = cfg.nonterminals[nt as usize].name.as_str();
    for k in 1..=max_k {
        let follow_set = &sets.follow(k).non_terminals[nt as usize];
        let tuples: Vec<KTuples> = productions
            .iter()
            .map(|&pi| {
                sets.first(k).productions[pi as usize]
                    .clone()
                    .k_concat(follow_set, k)
            })
            .collect();
        let disjoint = tuples.iter().enumerate().all(|(i, t1)| {
            tuples
                .iter()
                .enumerate()
                .all(|(j, t2)| i == j || t1.is_disjoint(t2))
        });
        if disjoint {
            return Ok(k);
        }
    }
    bail!("maximum lookahead k={max_k} exceeded for non-terminal {nt_name}")
}

/// Returns the maximum `k` over all non-terminals: the smallest lookahead
/// with which the whole grammar can be parsed by an LL(k) parser.
pub fn calculate_k(cfg: &Cfg, max_k: usize, sets: &KSets) -> Result<usize> {
    let mut k_max = 0;
    for nt in 0..cfg.nonterminals.len() {
        let k = decidable(cfg, nt as NonTerminalIndex, max_k, sets)?;
        k_max = k_max.max(k);
    }
    Ok(k_max)
}

/// Returns the lookahead k-tuples per production: FIRST_k of the
/// right-hand side concatenated with FOLLOW_k of the left-hand side.
///
/// The k used per non-terminal is the result of [`decidable`] (at least 1).
pub fn calculate_k_tuples(
    cfg: &Cfg,
    max_k: usize,
    sets: &KSets,
) -> Result<BTreeMap<ProductionIndex, KTuples>> {
    let mut result = BTreeMap::new();
    for nt in 0..cfg.nonterminals.len() {
        let nt = nt as NonTerminalIndex;
        // A non-terminal with a single production gets k = 0 from
        // `decidable`; the k-tuples still need a concrete k >= 1.
        let k = decidable(cfg, nt, max_k, sets)?.max(1);
        let follow_set = &sets.follow(k).non_terminals[nt as usize];
        for pi in matching_productions(cfg, nt) {
            let tuples = sets.first(k).productions[pi as usize]
                .clone()
                .k_concat(follow_set, k);
            result.insert(pi, tuples);
        }
    }
    Ok(result)
}

/// Builds one lookahead DFA per non-terminal by uniting the DFAs of its
/// productions. Returns an error if the lookahead tuples of two
/// productions of the same non-terminal overlap, i.e. the production to
/// choose cannot be predicted unambiguously.
pub fn calculate_lookahead_dfas(
    cfg: &Cfg,
    max_k: usize,
) -> Result<BTreeMap<NonTerminalIndex, LookaheadDFA>> {
    let sets = KSets::new(cfg, max_k);
    let k_tuples = calculate_k_tuples(cfg, max_k, &sets)?;
    let mut result: BTreeMap<NonTerminalIndex, LookaheadDFA> = BTreeMap::new();
    // `k_tuples` iterates in production-index order, so the DFAs of a
    // non-terminal's productions are united in a deterministic order.
    for (pi, tuples) in k_tuples {
        let nt = cfg.productions[pi as usize].lhs;
        let dfa = LookaheadDFA::from_k_tuples(&tuples, pi);
        if let Some(existing) = result.remove(&nt) {
            let union = existing.unite(&dfa).map_err(|e| {
                e.context(format!(
                    "non-terminal {}",
                    cfg.nonterminals[nt as usize].name
                ))
            })?;
            result.insert(nt, union);
        } else {
            result.insert(nt, dfa);
        }
    }
    Ok(result)
}

/// Returns the conflicting production pairs of a non-terminal at the given
/// lookahead `k` (in `1..=MAX_K`): `(prod_i, tuples_i, prod_j, tuples_j)`
/// where the lookahead k-tuples of the two productions overlap. Intended
/// for diagnostics when a grammar turns out not to be LL(k).
pub fn explain_conflicts(
    cfg: &Cfg,
    nt: NonTerminalIndex,
    k: usize,
    sets: &KSets,
) -> Result<Vec<(ProductionIndex, KTuples, ProductionIndex, KTuples)>> {
    let productions = matching_productions(cfg, nt);
    if productions.is_empty() {
        bail!(
            "non-terminal {} isn't part of the grammar",
            cfg.nonterminals[nt as usize].name
        );
    }
    if productions.len() == 1 {
        return Ok(Vec::new());
    }
    let follow_set = &sets.follow(k).non_terminals[nt as usize];
    let tuples: Vec<(ProductionIndex, KTuples)> = productions
        .iter()
        .map(|&pi| {
            (
                pi,
                sets.first(k).productions[pi as usize]
                    .clone()
                    .k_concat(follow_set, k),
            )
        })
        .collect();
    let mut conflicts = Vec::new();
    for (i, ki) in &tuples {
        for (j, kj) in &tuples {
            if i != j
                && !ki.is_disjoint(kj)
                && !conflicts.iter().any(|(p1, _, p2, _)| p1 != i && p2 != j)
            {
                conflicts.push((*i, ki.clone(), *j, kj.clone()));
            }
        }
    }
    Ok(conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::par_parser::parse_grammar;

    // The same grammar as parol's `check_decidable` test.
    const TEST_GRAMMAR: &str = r#"
%start S
%%
S: "a" X;
X: "b" S | "a" Y "b" Y;
Y: "b" "a" | "a" Z;
Z: "a" Z X;
"#;

    fn cfg_of(input: &str) -> Cfg {
        let grammar = parse_grammar(input).expect("grammar should parse");
        build_cfg(&grammar).expect("cfg should build")
    }

    fn nt_idx(cfg: &Cfg, name: &str) -> NonTerminalIndex {
        cfg.nonterminals
            .iter()
            .position(|nt| nt.name == name)
            .unwrap_or_else(|| panic!("non-terminal '{name}' not found"))
            as NonTerminalIndex
    }

    #[test]
    fn test_decidable_and_calculate_k() {
        let cfg = cfg_of(TEST_GRAMMAR);
        let sets = KSets::new(&cfg, 5);
        let s = nt_idx(&cfg, "S");
        let x = nt_idx(&cfg, "X");
        let y = nt_idx(&cfg, "Y");
        let z = nt_idx(&cfg, "Z");
        // Single-production non-terminals are decidable with k = 0.
        assert_eq!(0, decidable(&cfg, s, 5, &sets).unwrap());
        assert_eq!(0, decidable(&cfg, z, 5, &sets).unwrap());
        // X: bS vs. aYbY, and Y: ba vs. aZ: distinguishable with k = 1.
        assert_eq!(1, decidable(&cfg, x, 5, &sets).unwrap());
        assert_eq!(1, decidable(&cfg, y, 5, &sets).unwrap());
        assert_eq!(1, calculate_k(&cfg, 5, &sets).unwrap());
    }

    #[test]
    fn test_k_exceeded() {
        // Both productions of S derive "a" "c"; no k helps.
        let cfg = cfg_of(
            r#"
%start S
%%
S: "a" X;
S: "a" Y;
X: "c";
Y: "c";
"#,
        );
        let sets = KSets::new(&cfg, 3);
        let s = nt_idx(&cfg, "S");
        let err = decidable(&cfg, s, 3, &sets).unwrap_err();
        assert!(err.to_string().contains("maximum lookahead"), "{err}");
        assert!(calculate_k(&cfg, 3, &sets).is_err());
        assert!(calculate_lookahead_dfas(&cfg, 3).is_err());
    }

    #[test]
    fn test_calculate_lookahead_dfas() {
        let cfg = cfg_of(TEST_GRAMMAR);
        let dfas = calculate_lookahead_dfas(&cfg, 5).unwrap();
        assert_eq!(4, dfas.len());
        // S has a single production; its tuple is [a] (k-complete, so the
        // FOLLOW concatenation short-circuits): DFA with one transition.
        let s = nt_idx(&cfg, "S");
        let dfa_s = dfas.get(&s).unwrap();
        assert_eq!(2, dfa_s.states.len());
        assert_eq!(1, dfa_s.k);
        // X has two productions with tuples [b] and [a]: the union shares
        // the start state, so it has 3 states.
        let x = nt_idx(&cfg, "X");
        let dfa_x = dfas.get(&x).unwrap();
        assert_eq!(3, dfa_x.states.len());
        assert_eq!(1, dfa_x.k);
    }

    #[test]
    fn test_calculate_k_tuples() {
        let cfg = cfg_of(TEST_GRAMMAR);
        let sets = KSets::new(&cfg, 5);
        let tuples = calculate_k_tuples(&cfg, 5, &sets).unwrap();
        // One k-tuple set per production.
        assert_eq!(cfg.productions.len(), tuples.len());
        // The lookahead of production 0 (S -> a X) starts with terminal a.
        let first_tuple = tuples.get(&0).unwrap().sorted().remove(0);
        let terminals: Vec<u16> = first_tuple.terminals().iter().collect();
        assert!(!terminals.is_empty());
    }

    #[test]
    fn test_explain_conflicts() {
        let cfg = cfg_of(
            r#"
%start S
%%
S: "a" X;
S: "a" Y;
X: "c";
Y: "d";
"#,
        );
        let sets = KSets::new(&cfg, 2);
        let s = nt_idx(&cfg, "S");
        let conflicts = explain_conflicts(&cfg, s, 1, &sets).unwrap();
        assert_eq!(1, conflicts.len());
        assert_eq!(0, conflicts[0].0);
        assert_eq!(1, conflicts[0].2);
    }

    #[test]
    fn test_explain_conflicts_none() {
        let cfg = cfg_of(TEST_GRAMMAR);
        let sets = KSets::new(&cfg, 5);
        let x = nt_idx(&cfg, "X");
        assert!(explain_conflicts(&cfg, x, 1, &sets).unwrap().is_empty());
        // A single-production non-terminal never conflicts.
        let s = nt_idx(&cfg, "S");
        assert!(explain_conflicts(&cfg, s, 1, &sets).unwrap().is_empty());
    }
}
