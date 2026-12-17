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
//! This is a port of parol's `analysis/k_decision.rs`, including its lazy
//! cache: FIRST/FOLLOW sets are computed per level only when a decision or
//! tuple construction needs them, bottom-up from the lowest missing level,
//! each level warm-started from the previous one. A grammar that is LL(k')
//! with k' < max_k never pays for levels above k'.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use log::debug;

use super::first_k_seeded;
use super::follow_k_seeded;
use super::k_tuples::KTuples;
use super::lookahead_dfa::LookaheadDFA;
use super::MAX_K;
use crate::grammar::{Cfg, NonTerminalIndex, ProductionIndex};

/// Lazily computed FIRST(k)/FOLLOW(k) set cache for `k = 1..=max_k`.
///
/// A level is computed on first use — recursively from the lowest missing
/// level upward, so every computation can warm-start from its immediate
/// predecessor. Levels are exact fixed points: warm starting only shrinks
/// the number of iteration passes, never changes the result.
#[derive(Debug)]
pub struct SetCache {
    first: Vec<Option<super::FirstSet>>,
    follow: Vec<Option<super::FollowSet>>,
}

impl SetCache {
    /// Creates an empty cache for levels `1..=max_k`.
    pub fn new(max_k: usize) -> Self {
        assert!(
            (1..=MAX_K).contains(&max_k),
            "max_k must be in 1..={MAX_K}, got {max_k}"
        );
        Self {
            first: vec![None; max_k],
            follow: vec![None; max_k],
        }
    }

    /// Ensures the FIRST(k) sets exist, computing all lower missing levels
    /// first (bottom-up), and returns them.
    pub fn get_first(&mut self, cfg: &Cfg, k: usize) -> &super::FirstSet {
        assert!(
            (1..=MAX_K).contains(&k),
            "k must be in 1..={MAX_K}, got {k}"
        );
        if self.first[k - 1].is_none() {
            if k > 1 {
                self.ensure_first(cfg, k - 1);
            }
            self.compute_first(cfg, k);
        }
        self.first[k - 1].as_ref().unwrap()
    }

    /// Ensures the FOLLOW(k) sets exist (which also ensures FIRST(k)), and
    /// returns them. Lower missing levels are computed first.
    pub fn get_follow(&mut self, cfg: &Cfg, k: usize) -> &super::FollowSet {
        assert!(
            (1..=MAX_K).contains(&k),
            "k must be in 1..={MAX_K}, got {k}"
        );
        if self.follow[k - 1].is_none() {
            self.get_first(cfg, k);
            if k > 1 && self.follow[k - 2].is_none() {
                self.ensure_follow(cfg, k - 1);
            }
            self.compute_follow(cfg, k);
        }
        self.follow[k - 1].as_ref().unwrap()
    }

    fn ensure_first(&mut self, cfg: &Cfg, k: usize) {
        if self.first[k - 1].is_none() {
            if k > 1 {
                self.ensure_first(cfg, k - 1);
            }
            self.compute_first(cfg, k);
        }
    }

    fn ensure_follow(&mut self, cfg: &Cfg, k: usize) {
        if self.follow[k - 1].is_none() {
            self.get_first(cfg, k);
            if k > 1 && self.follow[k - 2].is_none() {
                self.ensure_follow(cfg, k - 1);
            }
            self.compute_follow(cfg, k);
        }
    }

    fn compute_first(&mut self, cfg: &Cfg, k: usize) {
        let t0 = std::time::Instant::now();
        // Warm start: seed level k from FIRST(k-1), re-derived for lookahead
        // k. Every seeded tuple is already a member of FIRST(k) — strings of
        // length <= k-1 are also strings of length <= k — so the iteration
        // still converges to exactly the same fixed point, only in fewer
        // passes.
        let seed: Option<Vec<KTuples>> = if k > 1 && self.first[k - 2].is_some() {
            Some(
                self.first[k - 2]
                    .as_ref()
                    .unwrap()
                    .non_terminals
                    .iter()
                    .map(|s| s.clone().set_k(k))
                    .collect(),
            )
        } else {
            None
        };
        let fs = first_k_seeded(cfg, k, seed.as_deref());
        debug!("ksets k={k}: first_k in {:.1}s", t0.elapsed().as_secs_f64());
        self.first[k - 1] = Some(fs);
    }

    fn compute_follow(&mut self, cfg: &Cfg, k: usize) {
        let t0 = std::time::Instant::now();
        // Warm start: seed level k with the (truncated) FOLLOW sets of
        // level k-1. Iteration only grows sets, so seeding below (or at)
        // the fixed point changes nothing about the result — it only cuts
        // away the passes a cold start needs to rebuild structure the
        // previous level already established.
        let seed: Option<Vec<KTuples>> = if k > 1 && self.follow[k - 2].is_some() {
            Some(
                self.follow[k - 2]
                    .as_ref()
                    .unwrap()
                    .non_terminals
                    .iter()
                    .map(|s| s.clone().set_k(k))
                    .collect(),
            )
        } else {
            None
        };
        // Owned clone: the borrow must not outlive this method's mutation of
        // the cache. One FirstSet copy per level is negligible next to the
        // computation itself.
        let first_set = self.first[k - 1].as_ref().unwrap().clone();
        let (_, fl) = follow_k_seeded(cfg, k, &first_set, seed.as_deref());
        debug!(
            "ksets k={k}: follow_k in {:.1}s",
            t0.elapsed().as_secs_f64()
        );
        self.follow[k - 1] = Some(fl);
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
pub fn decidable(
    cfg: &Cfg,
    nt: NonTerminalIndex,
    max_k: usize,
    sets: &mut SetCache,
) -> Result<usize> {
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
        // Owned clones so that the FOLLOW reference below does not keep the
        // cache borrow-locked while FIRST sets of other levels are fetched.
        let prods_first: Vec<KTuples> = productions
            .iter()
            .map(|&pi| sets.get_first(cfg, k).productions[pi as usize].clone())
            .collect();
        let follow_nt = sets.get_follow(cfg, k);
        let tuples: Vec<KTuples> = prods_first
            .iter()
            .map(|t| t.clone().k_concat(&follow_nt.non_terminals[nt as usize], k))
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
pub fn calculate_k(cfg: &Cfg, max_k: usize, sets: &mut SetCache) -> Result<usize> {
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
    sets: &mut SetCache,
) -> Result<BTreeMap<ProductionIndex, KTuples>> {
    let mut result = BTreeMap::new();
    for nt in 0..cfg.nonterminals.len() {
        let nt = nt as NonTerminalIndex;
        // A non-terminal with a single production gets k = 0 from
        // `decidable`; the k-tuples still need a concrete k >= 1.
        let k = decidable(cfg, nt, max_k, sets)?.max(1);
        let follow_nt = sets.get_follow(cfg, k).non_terminals[nt as usize].clone();
        for pi in matching_productions(cfg, nt) {
            let first_prod = sets.get_first(cfg, k).productions[pi as usize].clone();
            result.insert(pi, first_prod.k_concat(&follow_nt, k));
        }
    }
    Ok(result)
}

/// Builds one lookahead DFA per non-terminal by uniting the DFAs of its
/// productions. Returns an error if the lookahead tuples of two productions
/// of the same non-terminal overlap, i.e. the production to choose cannot be
/// predicted unambiguously.
///
/// The resulting DFAs are minimized afterwards (merging equivalent states),
/// which keeps the transition tables baked into generated parsers small;
/// conflict detection happens during the unions, before any merging.
pub fn calculate_lookahead_dfas(
    cfg: &Cfg,
    max_k: usize,
) -> Result<BTreeMap<NonTerminalIndex, LookaheadDFA>> {
    let mut sets = SetCache::new(max_k);
    let k_tuples = calculate_k_tuples(cfg, max_k, &mut sets)?;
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

    // Minimize every DFA: equivalent states merge into their class
    // representative, shrinking the transition tables without changing the
    // predicted production numbers.
    let before: usize = result.values().map(|dfa| dfa.states.len()).sum();
    for dfa in result.values_mut() {
        dfa.minimize();
    }
    let after: usize = result.values().map(|dfa| dfa.states.len()).sum();
    log::debug!("minimized lookahead DFAs: {before} -> {after} states");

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
    sets: &mut SetCache,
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
    let follow_nt = sets.get_follow(cfg, k).non_terminals[nt as usize].clone();
    let tuples: Vec<(ProductionIndex, KTuples)> = productions
        .iter()
        .map(|&pi| {
            (
                pi,
                sets.get_first(cfg, k).productions[pi as usize]
                    .clone()
                    .k_concat(&follow_nt, k),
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
        let mut sets = SetCache::new(5);
        let s = nt_idx(&cfg, "S");
        let x = nt_idx(&cfg, "X");
        let y = nt_idx(&cfg, "Y");
        let z = nt_idx(&cfg, "Z");
        // Single-production non-terminals are decidable with k = 0.
        assert_eq!(0, decidable(&cfg, s, 5, &mut sets).unwrap());
        assert_eq!(0, decidable(&cfg, z, 5, &mut sets).unwrap());
        // X: bS vs. aYbY, and Y: ba vs. aZ: distinguishable with k = 1.
        assert_eq!(1, decidable(&cfg, x, 5, &mut sets).unwrap());
        assert_eq!(1, decidable(&cfg, y, 5, &mut sets).unwrap());
        assert_eq!(1, calculate_k(&cfg, 5, &mut sets).unwrap());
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
        let mut sets = SetCache::new(3);
        let s = nt_idx(&cfg, "S");
        let err = decidable(&cfg, s, 3, &mut sets).unwrap_err();
        assert!(err.to_string().contains("maximum lookahead"), "{err}");
        assert!(calculate_k(&cfg, 3, &mut sets).is_err());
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
        let mut sets = SetCache::new(5);
        let tuples = calculate_k_tuples(&cfg, 5, &mut sets).unwrap();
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
        let mut sets = SetCache::new(2);
        let s = nt_idx(&cfg, "S");
        let conflicts = explain_conflicts(&cfg, s, 1, &mut sets).unwrap();
        assert_eq!(1, conflicts.len());
        assert_eq!(0, conflicts[0].0);
        assert_eq!(1, conflicts[0].2);
    }

    #[test]
    fn test_explain_conflicts_none() {
        let cfg = cfg_of(TEST_GRAMMAR);
        let mut sets = SetCache::new(5);
        let x = nt_idx(&cfg, "X");
        assert!(explain_conflicts(&cfg, x, 1, &mut sets).unwrap().is_empty());
        // A single-production non-terminal never conflicts.
        let s = nt_idx(&cfg, "S");
        assert!(explain_conflicts(&cfg, s, 1, &mut sets).unwrap().is_empty());
    }

    #[test]
    fn test_lazy_cache_levels_are_stable() {
        // Computing a higher level must not change lower ones, and repeated
        // fetches must return the cached (identical) sets.
        let cfg = cfg_of(TEST_GRAMMAR);
        let mut sets = SetCache::new(5);
        let f4 = sets.get_first(&cfg, 4).non_terminals.clone();
        assert_eq!(f4.len(), cfg.nonterminals.len());
        // Level 3 is requested after 4 — computed bottom-up, untouched by it.
        let f3 = sets.get_first(&cfg, 3).non_terminals.clone();
        assert_eq!(f3.len(), cfg.nonterminals.len());
        let f4_again = sets.get_first(&cfg, 4).non_terminals.clone();
        assert_eq!(f4, f4_again);
        // FOLLOW(5) forces all levels up to 5 for both FIRST and FOLLOW.
        let s5 = sets.get_follow(&cfg, 5).non_terminals.clone();
        assert_eq!(s5.len(), cfg.nonterminals.len());
    }
}
