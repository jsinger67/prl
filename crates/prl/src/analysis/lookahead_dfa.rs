//! Lookahead DFAs: production selection from a terminal lookahead.
//!
//! A lookahead DFA is a trie over terminal sequences built from the
//! k-tuples of one or more productions. Walking the DFA with the next
//! tokens of the input yields the production number to choose. An
//! accepting state carries the production index (`prod_num`); the start
//! state (id 0) is accepting when the epsilon tuple is present.
//!
//! This is a port of parol's `analysis/lookahead_dfa.rs`, adapted to
//! prl's index-based types. One intentional deviation: `unite` no longer
//! overwrites an accepting state's production number when the other DFA's
//! corresponding state is non-accepting (parol's unconditional
//! `coin_state` could destroy a valid prediction there).
//!
//! After all DFAs are built, [`LookaheadDFA::minimize`] merges equivalent
//! states, which shrinks the transition tables baked into generated parsers
//! substantially on grammars with repeating lookahead structure.

use std::collections::BTreeMap;
use std::fmt::{Display, Formatter};

use anyhow::{bail, Result};

use super::k_tuples::KTuples;
use crate::grammar::{ProductionIndex, TerminalIndex};

/// Index type of DFA states.
pub type StateIndex = usize;

/// Production number of a DFA state.
pub type CompiledProductionIndex = i32;

/// Invalid production number; it denotes a non-accepting state.
pub const INVALID_PROD: CompiledProductionIndex = -1;

/// A single state of a lookahead DFA.
#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct DFAState {
    /// A unique state number: the index into the array of states.
    pub id: StateIndex,
    /// Production number, used to detect conflicts.
    /// A conflict occurs when combining two states that are both
    /// accepting and have different production numbers.
    pub prod_num: CompiledProductionIndex,
}

impl DFAState {
    pub(crate) fn is_accepting(&self) -> bool {
        self.prod_num >= 0
    }
}

impl Display for DFAState {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let prod_num = if self.prod_num == INVALID_PROD {
            String::new()
        } else {
            format!(", Pr({})", self.prod_num)
        };
        let accepted = if self.is_accepting() {
            ", accepting"
        } else {
            ""
        };
        write!(f, "Id({}{}){}", self.id, accepted, prod_num)
    }
}

/// The lookahead DFA, used to calculate a production number from a
/// sequence of terminals.
///
/// The start state is per definition always the state with index 0.
#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct LookaheadDFA {
    /// DFA states.
    pub states: Vec<DFAState>,
    /// The transition relation: from-state -> terminal -> to-state.
    pub transitions: BTreeMap<StateIndex, BTreeMap<TerminalIndex, StateIndex>>,
    /// Maximum number of tokens needed to reach an accepting state;
    /// equivalent to the maximum length over all contributing k-tuples.
    pub k: usize,
}

/// Internal type: information about a possible transition from a given
/// state via a given terminal.
#[derive(Debug, Clone, Eq, PartialEq)]
enum TransitionInfo {
    /// No transition from the state via the terminal exists.
    NoTransition,
    /// Other transitions exist from the state, but not via the terminal.
    OtherTransitions,
    /// A transition exists; contains the index of the to-state.
    TransitionExists(StateIndex),
}

impl LookaheadDFA {
    /// Creates a DFA from k-tuples: converts terminal sequences into a
    /// trie data structure.
    pub fn from_k_tuples(k_tuples: &KTuples, prod_num: ProductionIndex) -> Self {
        let mut dfa = Self {
            states: vec![DFAState {
                id: 0,
                prod_num: if k_tuples.is_empty() {
                    prod_num as CompiledProductionIndex
                } else {
                    INVALID_PROD
                },
            }],
            transitions: BTreeMap::new(),
            k: 0,
        };
        for k_tuple in k_tuples.sorted() {
            let mut current_state = 0;
            if !k_tuple.is_eps() {
                for terminal in k_tuple.terminals().iter() {
                    current_state = dfa.add_transition(current_state, terminal);
                }
                dfa.k = dfa.k.max(k_tuple.len());
            }
            // The last state of a tuple is always accepting and needs to
            // have a valid production number.
            dfa.states[current_state].prod_num = prod_num as CompiledProductionIndex;
        }
        dfa
    }

    fn add_transition(&mut self, from_state: StateIndex, terminal: TerminalIndex) -> StateIndex {
        match self.transition_info(from_state, terminal) {
            TransitionInfo::TransitionExists(to_state) => to_state,
            TransitionInfo::OtherTransitions => {
                // The from-state already has transitions, but not via the
                // given terminal: add a new transition to a new state.
                let to_state = self.new_state();
                self.transitions
                    .get_mut(&from_state)
                    .unwrap()
                    .insert(terminal, to_state);
                to_state
            }
            TransitionInfo::NoTransition => {
                let to_state = self.new_state();
                self.transitions
                    .insert(from_state, BTreeMap::from([(terminal, to_state)]));
                to_state
            }
        }
    }

    fn new_state(&mut self) -> StateIndex {
        let id = self.states.len();
        self.states.push(DFAState {
            id,
            prod_num: INVALID_PROD,
        });
        id
    }

    fn transition_info(&self, from_state: StateIndex, terminal: TerminalIndex) -> TransitionInfo {
        match self.transitions.get(&from_state) {
            Some(transitions) => match transitions.get(&terminal) {
                Some(&to_state) => TransitionInfo::TransitionExists(to_state),
                None => TransitionInfo::OtherTransitions,
            },
            None => TransitionInfo::NoTransition,
        }
    }
}

impl LookaheadDFA {
    /// Returns the union of self and other without changing self.
    /// Returns an error if a conflict in the accepting states' production
    /// numbers exists.
    pub fn union(&self, other: &Self) -> Result<Self> {
        self.clone().unite(other)
    }

    /// Returns the union of self and other while consuming self.
    /// Returns an error if a conflict in the accepting states' production
    /// numbers exists.
    pub fn unite(mut self, other: &Self) -> Result<Self> {
        // Helper map for other's states: state in other -> state in union.
        let mut state_mapping: BTreeMap<StateIndex, StateIndex> = BTreeMap::new();
        // The start state is per definition always 0!
        state_mapping.insert(0, 0);
        // The union may merge further states of `other` into `self`, so
        // iterate until the mapping stops growing.
        loop {
            let mut changed = false;
            for (from, transitions) in &other.transitions {
                if let Some(&result_from) = state_mapping.get(from) {
                    for (&terminal, &to_state) in transitions {
                        let result_state = self.add_transition(result_from, terminal);
                        if state_mapping.insert(to_state, result_state).is_none() {
                            changed = true;
                            let other_accepted = other.states[to_state].is_accepting();
                            let other_prod_num = other.states[to_state].prod_num;
                            let result_prod_num = self.states[result_state].prod_num;
                            if other_accepted {
                                if result_prod_num >= 0 && result_prod_num != other_prod_num {
                                    bail!(
                                        "Conflict in union operation detected:\n\
                                         Ambiguous production number prediction\n\
                                         {result_prod_num} <--> {other_prod_num}"
                                    );
                                }
                                self.states[result_state].prod_num = other_prod_num;
                            }
                            // Note: when other's state is not accepting, self's
                            // production number is kept as is. Overwriting it
                            // with INVALID_PROD (as parol does unconditionally)
                            // would destroy a valid prediction.
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        // The maximum lookahead length over both DFAs. (parol keeps self's
        // value only; taking the maximum is strictly more correct.)
        self.k = self.k.max(other.k);
        Ok(self)
    }
}

impl LookaheadDFA {
    /// Merges equivalent states (Hopcroft-style partition refinement).
    ///
    /// Two states are equivalent when they carry the same production number
    /// (an accepting state's production is part of its behaviour — the
    /// runtime returns it for a completed lookahead) and, for every terminal,
    /// either neither has a transition or both transition to equivalent
    /// states. Since classes only ever split, the refinement terminates after
    /// at most as many rounds as there are states (in practice far fewer:
    /// distinguishability propagates from the leaves up, and the tries have
    /// depth ≤ `k`).
    ///
    /// The start state keeps index 0 — its class representative is by
    /// construction the smallest old id, which is 0 for the class containing
    /// it. After the call, `states` only holds the surviving representatives
    /// (re-indexed contiguously) and every transition target points at its
    /// class representative, preserving the behaviour of [`eval`](runtime).
    pub fn minimize(&mut self) {
        let n = self.states.len();
        if n <= 1 {
            return;
        }

        // Initial partition: one class per distinct production number. All
        // non-accepting states share `INVALID_PROD` and thus start together.
        let mut class_of: Vec<StateIndex> = vec![];
        {
            let mut prod_to_class: BTreeMap<CompiledProductionIndex, StateIndex> = BTreeMap::new();
            for state in &self.states {
                match prod_to_class.get(&state.prod_num).copied() {
                    Some(id) => class_of.push(id),
                    None => {
                        // Class ids stay dense over *classes*, not states.
                        let id = prod_to_class.len();
                        prod_to_class.insert(state.prod_num, id);
                        class_of.push(id);
                    }
                }
            }
        }

        // Refinement rounds: regroup states by (production number, the map of
        // terminal -> target class). Classes only split, never merge, so the
        // loop ends as soon as the class count stops growing. Afterwards
        // `class_of` holds the final partition.
        loop {
            let mut next_class_of: Vec<StateIndex> = vec![];
            let mut signature_to_class: BTreeMap<
                (CompiledProductionIndex, Vec<(TerminalIndex, StateIndex)>),
                StateIndex,
            > = BTreeMap::new();
            for s in 0..n {
                // The BTreeMap iterates terminals in order, so the signature
                // is deterministic without sorting. States with different
                // transition sets get different signatures: a terminal missing
                // in one state is simply absent from its map.
                let transitions: Vec<(TerminalIndex, StateIndex)> = self
                    .transitions
                    .get(&s)
                    .into_iter()
                    .flatten()
                    .map(|(&terminal, &to)| (terminal, class_of[to]))
                    .collect();
                let signature = (self.states[s].prod_num, transitions);
                match signature_to_class.get(&signature).copied() {
                    Some(id) => next_class_of.push(id),
                    None => {
                        // Ids stay dense over *classes* (the map's size before
                        // insertion), not over states: repeated signatures
                        // push the same id several times.
                        let id = signature_to_class.len();
                        signature_to_class.insert(signature, id);
                        next_class_of.push(id);
                    }
                }
            }
            let old_count = class_of.iter().max().map_or(0, |m| m + 1);
            let new_count = next_class_of.iter().max().map_or(0, |m| m + 1);
            if new_count == old_count {
                // No class split: the partition is stable (classes can only
                // refine, and both partitions have the same size).
                break;
            }
            class_of = next_class_of;
        }
        let num_classes = class_of.iter().max().map_or(0, |m| m + 1);

        // Representative of each class: the smallest old state id. The class
        // containing the start state therefore has representative 0.
        let mut rep_of_class: Vec<StateIndex> = vec![usize::MAX; num_classes];
        for (s, &c) in class_of.iter().enumerate() {
            if rep_of_class[c] == usize::MAX {
                rep_of_class[c] = s;
            }
        }

        // New indices: classes ordered by their representative (so the start
        // state's class — representative 0, the global minimum — is first and
        // keeps index 0). The ordering must be sorted: within a refinement
        // round class ids are assigned by signature discovery order, which
        // need not follow the representatives.
        let mut class_to_new: Vec<StateIndex> = vec![usize::MAX; num_classes];
        let mut order: Vec<(StateIndex /* rep */, StateIndex /* class */)> =
            (0..num_classes).map(|c| (rep_of_class[c], c)).collect();
        order.sort();
        for (new_id, &(_, class)) in order.iter().enumerate() {
            class_to_new[class] = new_id as StateIndex;
        }
        let old_to_new: Vec<StateIndex> = class_of.iter().map(|&c| class_to_new[c]).collect();

        // Rewrite the transition relation through the representatives.
        let mut new_transitions: BTreeMap<StateIndex, BTreeMap<TerminalIndex, StateIndex>> =
            BTreeMap::new();
        for (from, terminals) in &self.transitions {
            let new_from = old_to_new[*from];
            let entry = new_transitions.entry(new_from).or_default();
            for (&terminal, &to) in terminals {
                let new_to = old_to_new[to];
                if let Some(&previous) = entry.get(&terminal) {
                    // Two merged states agree on every terminal by definition
                    // of equivalence; differing targets would be a bug.
                    debug_assert_eq!(
                        previous, new_to,
                        "minimization bug: conflicting target for terminal {terminal}"
                    );
                }
                entry.insert(terminal, new_to);
            }
        }

        // Rebuild the state list from the representatives, in new-index order.
        let mut new_states: Vec<DFAState> = vec![];
        for &(rep, _) in &order {
            new_states.push(DFAState {
                id: new_states.len() as StateIndex,
                prod_num: self.states[rep].prod_num,
            });
        }

        self.states = new_states;
        self.transitions = new_transitions;
    }
}

impl Display for LookaheadDFA {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let states = self
            .states
            .iter()
            .map(|s| format!("  {s}"))
            .collect::<Vec<String>>()
            .join("\n");
        let transitions = self
            .transitions
            .iter()
            .map(|(s, t)| {
                let ts = t
                    .iter()
                    .map(|(terminal, to_state)| format!("  => {terminal} => {to_state}"))
                    .collect::<Vec<String>>()
                    .join("\n");
                format!("  {s}\n{ts}")
            })
            .collect::<Vec<String>>()
            .join("\n");
        write!(
            f,
            "States\n{states}\nTransitions:\n{transitions}\nk:{}\n",
            self.k
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::KTuple;

    const MTIX: usize = 100;
    const A: TerminalIndex = 1;
    const B: TerminalIndex = 2;
    const C: TerminalIndex = 3;
    const EOI: TerminalIndex = 0;

    fn tuples(k: usize, terms: &[&[TerminalIndex]]) -> KTuples {
        KTuples::from_tuples(
            k,
            MTIX,
            terms.iter().map(|t| KTuple::from_indices(k, MTIX, t)),
        )
    }

    #[test]
    fn test_from_k_tuples() {
        let k_tuples = tuples(
            4,
            &[
                &[EOI],
                &[A, EOI],
                &[A, A, EOI],
                &[A, A, A, EOI],
                &[A, A, A, A],
            ],
        );
        let dfa = LookaheadDFA::from_k_tuples(&k_tuples, 1);
        assert_eq!(9, dfa.states.len());
        assert_eq!(4, dfa.k);
        // No epsilon tuple: the start state is not accepting.
        assert!(!dfa.states[0].is_accepting());
        // The leaf states (ends of the tuples) are accepting; the state
        // after [a] is an inner state and stays non-accepting.
        for &id in &[1, 3, 5, 7, 8] {
            assert!(dfa.states[id].is_accepting(), "state {id}");
            assert_eq!(1, dfa.states[id].prod_num);
        }
        assert!(!dfa.states[2].is_accepting());
    }

    #[test]
    fn test_union() {
        let k_tuples1 = tuples(
            4,
            &[
                &[EOI],
                &[A, EOI],
                &[A, A, EOI],
                &[A, A, A, EOI],
                &[A, A, A, A],
            ],
        );
        let k_tuples2 = tuples(4, &[&[A, B, EOI], &[A, B, B, EOI], &[A, A, B, B]]);
        let dfa1 = LookaheadDFA::from_k_tuples(&k_tuples1, 1);
        let dfa2 = LookaheadDFA::from_k_tuples(&k_tuples2, 2);
        assert_eq!(9, dfa1.states.len());
        assert_eq!(9, dfa2.states.len());
        let union = dfa1.union(&dfa2).unwrap();
        assert_eq!(15, union.states.len());
        assert_eq!(4, union.k);
    }

    #[test]
    #[should_panic(expected = "Conflict in union operation detected")]
    fn test_union_finds_ambiguity() {
        // Both DFAs contain the tuple [a a a a], so the union detects
        // that two accepting states would get different production
        // numbers: an ambiguous production prediction.
        let k_tuples1 = tuples(
            4,
            &[
                &[EOI],
                &[A, EOI],
                &[A, A, EOI],
                &[A, A, A, EOI],
                &[A, A, A, A],
            ],
        );
        let k_tuples2 = tuples(4, &[&[A, B, EOI], &[A, B, B, EOI], &[A, A, A, A]]);
        let dfa1 = LookaheadDFA::from_k_tuples(&k_tuples1, 1);
        let dfa2 = LookaheadDFA::from_k_tuples(&k_tuples2, 2);
        let _ = dfa1.union(&dfa2).unwrap();
    }

    #[test]
    fn test_union_keeps_accepting_state() {
        // Regression test: the tuple [a] (production 1) is a strict
        // prefix of [a b] (production 2). After the union, the state
        // reached by [a] must stay accepting for production 1. parol's
        // unconditional coin_state overwrote it with INVALID_PROD and
        // lost the prediction.
        let dfa1 = LookaheadDFA::from_k_tuples(&tuples(2, &[&[A]]), 1);
        let dfa2 = LookaheadDFA::from_k_tuples(&tuples(2, &[&[A, B]]), 2);
        let union = dfa1.union(&dfa2).unwrap();
        assert_eq!(3, union.states.len());
        assert!(union.states[1].is_accepting());
        assert_eq!(1, union.states[1].prod_num);
        assert!(union.states[2].is_accepting());
        assert_eq!(2, union.states[2].prod_num);
    }

    #[test]
    fn test_epsilon_tuple_makes_start_accepting() {
        let mut k_tuples = KTuples::new(2, MTIX);
        assert!(k_tuples.insert(KTuple::epsilon(2, MTIX)));
        assert!(k_tuples.insert(KTuple::from_indices(2, MTIX, &[A])));
        let dfa = LookaheadDFA::from_k_tuples(&k_tuples, 7);
        // The epsilon tuple makes the start state accepting.
        assert!(dfa.states[0].is_accepting());
        assert_eq!(7, dfa.states[0].prod_num);
        // [a] adds one transition state, also accepting.
        assert_eq!(2, dfa.states.len());
        assert!(dfa.states[1].is_accepting());
        assert_eq!(7, dfa.states[1].prod_num);
    }

    /// A hand-built DFA with redundant states:
    ///
    ///     0 -(A)-> 1 -(B)-> 2 (Pr 5)
    ///     0 -(C)-> 3 -(B)-> 4 (Pr 5)
    ///
    /// States 1 and 3 are equivalent (same terminal, same production on the
    /// target), as are 2 and 4 — they must merge into two classes plus the
    /// pinned start state.
    fn redundant_dfa() -> LookaheadDFA {
        LookaheadDFA {
            states: vec![
                DFAState {
                    id: 0,
                    prod_num: INVALID_PROD,
                },
                DFAState {
                    id: 1,
                    prod_num: INVALID_PROD,
                },
                DFAState { id: 2, prod_num: 5 },
                DFAState {
                    id: 3,
                    prod_num: INVALID_PROD,
                },
                DFAState { id: 4, prod_num: 5 },
            ],
            transitions: BTreeMap::from([
                (0, BTreeMap::from([(A, 1), (C, 3)])),
                (1, BTreeMap::from([(B, 2)])),
                (3, BTreeMap::from([(B, 4)])),
            ]),
            k: 2,
        }
    }

    #[test]
    fn test_minimize_merges_equivalent_states() {
        let mut dfa = redundant_dfa();
        dfa.minimize();

        // Classes {0}, {1,3} (rep 1), {2,4} (rep 2) -> three states.
        assert_eq!(3, dfa.states.len());
        // The start state stays at index 0.
        assert_eq!(0, dfa.states[0].id);
        assert!(!dfa.states[0].is_accepting());
        let expected_transitions: BTreeMap<StateIndex, BTreeMap<TerminalIndex, StateIndex>> =
            BTreeMap::from([
                (0, BTreeMap::from([(A, 1), (C, 1)])),
                (1, BTreeMap::from([(B, 2)])),
            ]);
        assert_eq!(expected_transitions, dfa.transitions);
        assert_eq!(2, dfa.k);
    }

    #[test]
    fn test_minimize_keeps_a_minimum_dfa_unchanged() {
        // A minimal chain: every state is distinguishable.
        let mut dfa = LookaheadDFA::from_k_tuples(&tuples(3, &[&[A, B]]), 1);
        let before = dfa.clone();
        dfa.minimize();
        assert_eq!(before, dfa);
    }

    #[test]
    fn test_minimize_is_idempotent() {
        let mut dfa = redundant_dfa();
        dfa.minimize();
        let once = dfa.clone();
        dfa.minimize();
        assert_eq!(once, dfa);
    }

    #[test]
    fn test_minimize_keeps_different_productions_apart() {
        // The same shape as `redundant_dfa`, but the accepting states carry
        // different production numbers: they are *not* equivalent.
        let mut dfa = redundant_dfa();
        dfa.states[4].prod_num = 7;
        let before = dfa.clone();
        dfa.minimize();
        // Every state stays in its own class, so the identity mapping survives.
        assert_eq!(before, dfa);
    }
}
