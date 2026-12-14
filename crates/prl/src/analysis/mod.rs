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
//! system compiled from the [`Cfg`]:
//!
//! - [`first::first_k`] -- FIRST(k) per production and non-terminal.
//! - [`follow::follow_k`] -- FOLLOW(k) per non-terminal plus a position-keyed
//!   [`ResultMap`](follow::ResultMap) (the per-position lookahead sets that
//!   the lookahead DFA and parser generation consume).
//!
//! The design is a port of parol's optimized analysis (equation systems,
//! k-tuple packing, FxHashSet-based set storage), simplified for prl's
//! index-based `Cfg` (no terminal/non-terminal index functions needed).

pub mod compiled_terminal;
pub mod first;
pub mod follow;
pub mod k_tuple;
pub mod k_tuples;

pub use compiled_terminal::CompiledTerminal;
pub use first::{first_k, FirstSet};
pub use follow::{follow_k, FollowSet, ResultMap};
pub use k_tuple::KTuple;
pub use k_tuples::KTuples;

/// The maximum lookahead size.
///
/// k-tuples pack at most `MAX_K` terminals into 128 bits, i.e. 12 bits per
/// terminal, which limits the grammar to 4095 distinct terminals.
pub const MAX_K: usize = 10;
