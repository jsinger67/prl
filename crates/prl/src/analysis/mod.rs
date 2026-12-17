//! Grammar analysis: FIRST(k) and FOLLOW(k) computation.
//!
//! The analysis computes k-tuple sets for a lookahead size `k` in
//! `1..=MAX_K`. A *k-tuple* is a sequence of terminal indices of length at
//! most `k`, packed into a 128-bit integer where each terminal occupies a
//! fixed number of bits (see [`k_tuple`]). A set of k-tuples ([`k_tuples`])
//! carries an epsilon tuple (a production may derive the empty string) and
//! tracks *k-completeness*: a tuple is k-complete when it has `k` terminals
//! or ends with the end-of-input marker -- such a tuple can no longer be
//! extended and short-circuits concatenation.
//!
//! Both computations are monotone fixed-point iterations over an equation
//! system compiled from the [`crate::grammar::Cfg`]:
//!
//! - [`first::first_k`] -- FIRST(k) per production and non-terminal.
//! - [`follow::follow_k`] -- FOLLOW(k) per non-terminal plus a position-keyed
//!   [`ResultMap`] (the per-position lookahead sets that
//!   the lookahead DFA and parser generation consume).
//!
//! On top of these sets, [`k_decision`] computes the minimum lookahead per
//! non-terminal and [`lookahead_dfa`] builds the DFAs that map a terminal
//! lookahead to the production to choose.
//!
//! For LALR(1) grammars, [`lalr`] builds the LR parse table directly: it
//! constructs the LR(0) automaton, computes LALR lookaheads by fixed-point
//! propagation, and resolves conflicts in favor of shifting (shift-reduce)
//! or the earlier production (reduce-reduce). It does not use the k-tuple
//! machinery.
//!
//! The design is a port of parol's optimized analysis (equation systems,
//! k-tuple packing, FxHashSet-based set storage), simplified for prl's
//! index-based `Cfg` (no terminal/non-terminal index functions needed).

pub mod compiled_terminal;
pub mod first;
pub mod follow;
pub mod k_decision;
pub mod k_tuple;
pub mod k_tuples;
pub mod lalr;
pub mod left_recursion;
pub mod lookahead_dfa;
pub mod productivity;

pub use compiled_terminal::CompiledTerminal;
pub use first::{first_k, first_k_seeded, FirstSet};
pub use follow::{follow_k, follow_k_seeded, FollowSet, ResultMap};
pub use k_decision::{
    calculate_k, calculate_k_tuples, calculate_lookahead_dfas, decidable, explain_conflicts,
    SetCache,
};
pub use k_tuple::KTuple;
pub use k_tuples::KTuples;
pub use lalr::{calculate_lalr1_parse_table, Conflict, LR1State, LRAction, LRParseTable};
pub use left_recursion::{calculate_nullable_non_terminals, detect_left_recursive_non_terminals};
pub use lookahead_dfa::{DFAState, LookaheadDFA, StateIndex, INVALID_PROD};
pub use productivity::non_productive_non_terminals;

/// The maximum lookahead size.
///
/// k-tuples pack at most `MAX_K` terminals into 128 bits, i.e. 12 bits per
/// terminal, which limits the grammar to 4095 distinct terminals.
pub const MAX_K: usize = 10;
