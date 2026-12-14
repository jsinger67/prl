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
}
