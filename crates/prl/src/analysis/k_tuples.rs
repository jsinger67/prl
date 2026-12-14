//! A set of k-tuples with epsilon tracking and k-completeness.
//!
//! [`KTuples`] stores the k-tuples of a FIRST/FOLLOW set in an
//! [`FxHashSet`] and carries:
//!
//! - the lookahead size `k` all tuples were built for,
//! - the grammar's maximum terminal index (needed to (de)pack tuples),
//! - `k_complete`: true when every tuple in the set is k-complete, i.e. no
//!   tuple can be extended any further. This maintains the invariant
//!   `set.iter().all(KTuple::is_k_complete)`; an empty set is k-complete.
//!
//! The k-completeness flag lets the FOLLOW(k) computation skip the
//! concatenation with FOLLOW(LHS) when a suffix's FIRST set is already
//! k-complete.

use std::fmt::{Debug, Display, Error, Formatter};

use rustc_hash::FxHashSet;

use super::k_tuple::KTuple;
use crate::grammar::TerminalIndex;

type TuplesSet = FxHashSet<KTuple>;

/// A set of terminal strings (k-tuples), e.g. a FIRST(k) or FOLLOW(k) set.
#[derive(Clone, Eq, PartialEq)]
pub struct KTuples {
    set: TuplesSet,
    k: usize,
    max_terminal_index: usize,
    k_complete: bool,
}

impl KTuples {
    /// Creates an empty k-tuple set.
    pub fn new(k: usize, max_terminal_index: usize) -> Self {
        Self {
            set: TuplesSet::default(),
            k,
            max_terminal_index,
            k_complete: true,
        }
    }

    /// Creates a set with exactly one k-tuple.
    pub fn with_tuple(k: usize, max_terminal_index: usize, tuple: KTuple) -> Self {
        let k_complete = tuple.is_k_complete();
        Self {
            set: TuplesSet::from_iter([tuple]),
            k,
            max_terminal_index,
            k_complete,
        }
    }

    /// Creates the epsilon set: exactly one epsilon k-tuple.
    pub fn epsilon(k: usize, max_terminal_index: usize) -> Self {
        Self::with_tuple(
            k,
            max_terminal_index,
            KTuple::epsilon(k, max_terminal_index),
        )
    }

    /// Creates the end-of-input set: exactly one EOI k-tuple, which is
    /// always k-complete.
    pub fn end(k: usize, max_terminal_index: usize) -> Self {
        Self::with_tuple(k, max_terminal_index, KTuple::end(k, max_terminal_index))
    }

    /// Creates a set with the single tuple of the given terminal indices.
    pub fn from_terminal_indices(
        k: usize,
        max_terminal_index: usize,
        terminals: &[TerminalIndex],
    ) -> Self {
        Self::with_tuple(
            k,
            max_terminal_index,
            KTuple::from_indices(k, max_terminal_index, terminals),
        )
    }

    /// Creates a set from an iterator of k-tuples.
    pub fn from_tuples(
        k: usize,
        max_terminal_index: usize,
        tuples: impl IntoIterator<Item = KTuple>,
    ) -> Self {
        let mut this = Self::new(k, max_terminal_index);
        for tuple in tuples {
            this.insert(tuple);
        }
        this
    }

    /// Inserts a k-tuple, returning false if it was already present.
    pub fn insert(&mut self, tuple: KTuple) -> bool {
        debug_assert!(self.k >= tuple.k());
        let complete = tuple.is_k_complete();
        let inserted = self.set.insert(tuple);
        if inserted && !complete {
            self.k_complete = false;
        }
        inserted
    }

    /// Appends another set to self, returning true if self changed.
    pub fn append(&mut self, mut other: Self) -> bool {
        let count = self.set.len();
        self.set.extend(other.set.drain());
        self.k_complete &= other.k_complete;
        debug_assert!(
            !self.k_complete || self.set.iter().all(|t| t.is_k_complete()),
            "k_complete invariant violated"
        );
        count != self.set.len()
    }

    /// Creates a union of self and other, returning it with a changed flag.
    pub fn union(&self, other: &Self) -> (Self, bool) {
        let mut tuples = self.clone();
        let changed = tuples.union_in_place(other);
        (tuples, changed)
    }

    /// Extends self with all tuples from other; returns true if self changed.
    pub fn union_in_place(&mut self, other: &Self) -> bool {
        debug_assert_eq!(self.k, other.k);
        debug_assert_eq!(self.max_terminal_index, other.max_terminal_index);

        let mut changed = false;
        let mut inserted_incomplete = false;

        for tuple in &other.set {
            if self.set.insert(*tuple) {
                changed = true;
                if !tuple.is_k_complete() {
                    inserted_incomplete = true;
                }
            }
        }

        if inserted_incomplete {
            self.k_complete = false;
        }

        changed
    }

    /// Creates the intersection of self and other.
    pub fn intersection(&self, other: &Self) -> Self {
        let mut tuples = Self {
            set: self
                .set
                .intersection(&other.set)
                .cloned()
                .collect::<TuplesSet>(),
            k: self.k,
            max_terminal_index: self.max_terminal_index,
            k_complete: true,
        };
        tuples.update_completeness();
        tuples
    }

    /// Returns the number of k-tuples.
    pub fn len(&self) -> usize {
        self.set.len()
    }

    /// Checks if the set is empty.
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Clears the set of tuples while retaining allocated capacity.
    pub fn clear(&mut self) {
        self.set.clear();
        self.k_complete = true;
    }

    /// Checks if all tuples in the set are k-complete.
    pub fn is_k_complete(&self) -> bool {
        self.k_complete
    }

    /// Checks if self and other are disjoint.
    pub fn is_disjoint(&self, other: &Self) -> bool {
        self.set.is_disjoint(&other.set)
    }

    /// k-concatenates self with other with respect to `k`.
    ///
    /// Complete tuples are kept unchanged (a k-complete tuple cannot be
    /// extended); incomplete tuples are concatenated with all tuples of
    /// other, which handles the epsilon cases: `w + eps = w` and
    /// `eps + w = w`.
    pub fn k_concat(mut self, other: &Self, k: usize) -> Self {
        // Always keep complete tuples, but process incomplete ones even if
        // the set is marked complete. This ensures epsilon-tuples are
        // concatenated correctly.
        let (complete, incomplete): (TuplesSet, TuplesSet) =
            self.set.iter().partition(|t| t.is_k_complete());
        self.set = complete;
        if !incomplete.is_empty() {
            self.set.extend(
                incomplete
                    .iter()
                    .flat_map(|t| other.set.iter().map(move |o| t.k_concat(o, k))),
            );
        }
        self.update_completeness();
        self
    }

    /// Conversion to string with the help of the terminals slice.
    pub fn to_string(&self, terminals: &[String]) -> String {
        format!(
            "{{{}}}(k={})",
            self.sorted()
                .iter()
                .map(|t| t.to_string(terminals))
                .collect::<Vec<String>>()
                .join(", "),
            self.k
        )
    }

    /// Sets the lookahead size, re-deriving the k-completeness of every
    /// tuple and of the set.
    pub fn set_k(mut self, k: usize) -> Self {
        self.set = self.set.iter().map(|t| t.set_k(k)).collect::<TuplesSet>();
        self.k = k;
        self.update_completeness();
        self
    }

    /// Returns a sorted representation of self.
    pub fn sorted(&self) -> Vec<KTuple> {
        let mut sorted_k_tuples: Vec<KTuple> = self.set.iter().cloned().collect();
        sorted_k_tuples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sorted_k_tuples
    }

    fn update_completeness(&mut self) {
        self.k_complete = self.set.iter().all(|t| t.is_k_complete());
    }
}

impl Debug for KTuples {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(
            f,
            "{{{}}}(k={})",
            self.sorted()
                .iter()
                .map(|e| format!("{e:?}"))
                .collect::<Vec<String>>()
                .join(", "),
            self.k
        )
    }
}

impl Display for KTuples {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(
            f,
            "{{{}}}(k={})",
            self.set
                .iter()
                .map(|e| format!("{e}"))
                .collect::<Vec<String>>()
                .join(", "),
            self.k
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::compiled_terminal::EPS;
    use super::*;

    #[test]
    fn test_k_concat_epsilon() {
        let tuples1 = KTuples::from_terminal_indices(1, 1, &[EPS]);
        let tuples2 = KTuples::from_terminal_indices(1, 1, &[EPS]);
        let result = tuples1.k_concat(&tuples2, 1);
        let expected = KTuples::from_terminal_indices(1, 1, &[EPS]);
        assert_eq!(expected, result, "[eps] + [eps] = [eps]");
    }

    #[test]
    fn test_k_concat_terminal_epsilon() {
        let tuples1 = KTuples::from_terminal_indices(1, 1, &[1]);
        let tuples2 = KTuples::from_terminal_indices(1, 1, &[EPS]);
        let result = tuples1.k_concat(&tuples2, 1);
        let expected = KTuples::from_terminal_indices(1, 1, &[1]);
        assert_eq!(expected, result, "[a] + [eps] = [a]");
    }

    #[test]
    fn test_k_concat_epsilon_terminal() {
        let tuples1 = KTuples::from_terminal_indices(1, 1, &[EPS]);
        let tuples2 = KTuples::from_terminal_indices(1, 1, &[1]);
        let result = tuples1.k_concat(&tuples2, 1);
        let expected = KTuples::from_terminal_indices(1, 1, &[1]);
        assert_eq!(expected, result, "[eps] + [a] = [a]");
    }

    #[test]
    fn test_k_concat_terminal() {
        // k = 1: [a] + [b] = [a]
        let tuples1 = KTuples::from_terminal_indices(1, 1, &[1]);
        let tuples2 = KTuples::from_terminal_indices(1, 1, &[2]);
        let result = tuples1.k_concat(&tuples2, 1);
        let expected = KTuples::from_terminal_indices(1, 1, &[1]);
        assert_eq!(expected, result, "1: [a] + [b] = [a]");
    }

    #[test]
    fn test_k_concat_terminal_multiple() {
        // k = 2: [a] + [b] = [ab]
        let tuples1 = KTuples::from_terminal_indices(2, 2, &[1]);
        let tuples2 = KTuples::from_terminal_indices(2, 2, &[2]);
        let result = tuples1.k_concat(&tuples2, 2);
        let expected = KTuples::from_terminal_indices(2, 2, &[1, 2]);
        assert_eq!(expected, result, "2: [a] + [b] = [ab]");
    }

    #[test]
    fn k_tuples_eq_positive() {
        let mk = || {
            KTuples::from_tuples(
                6,
                4,
                [
                    KTuple::from_indices(6, 4, &[1, 2, 3]),
                    KTuple::from_indices(6, 4, &[1, 2, 4]),
                ],
            )
        };
        assert_eq!(mk(), mk());
    }

    #[test]
    fn k_tuples_eq_negative() {
        let tuples1 = KTuples::from_tuples(
            6,
            4,
            [
                KTuple::from_indices(6, 4, &[1, 2, 3]),
                KTuple::from_indices(6, 4, &[1, 2, 4]),
            ],
        );
        let tuples2 = KTuples::from_tuples(
            6,
            8,
            [
                KTuple::from_indices(6, 8, &[5, 6, 7]),
                KTuple::from_indices(6, 8, &[5, 8]),
            ],
        );
        assert_ne!(tuples1, tuples2);
    }

    #[test]
    fn test_k_concat_preserves_k_complete() {
        // A k-complete set, e.g. END
        let complete = KTuples::end(2, 10);
        // Any other set
        let other = KTuples::from_terminal_indices(2, 10, &[1, 2]);

        let complete_clone = complete.clone();
        let res = complete.k_concat(&other, 2);
        // k-complete concatenation must be a no-op
        assert_eq!(res, complete_clone);
        assert!(res.is_k_complete(), "k_complete must be preserved");
    }

    #[test]
    fn test_k_concat_epsilon_does_not_lose_completeness() {
        // Use k = 2 so [1] is not k-complete and epsilon-concatenation is
        // observable.
        let left = KTuples::from_tuples(
            2,
            1,
            [KTuple::epsilon(2, 1), KTuple::from_indices(2, 1, &[1])],
        );
        let right = KTuples::from_terminal_indices(2, 1, &[1]);

        let res = left.k_concat(&right, 2);

        // eps + [1] = [1]
        // [1] + [1] = [1,1]
        // Result must contain [1,1]
        let expected_tuple = KTuple::from_indices(2, 1, &[1, 1]);
        let sorted = res.sorted();
        assert!(
            sorted.contains(&expected_tuple),
            "epsilon-concatenation lost: [1,1] not in result"
        );
    }
}
