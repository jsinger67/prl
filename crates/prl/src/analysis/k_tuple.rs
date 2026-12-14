//! k-tuples: terminal strings packed into a 128-bit integer.
//!
//! A [`Terminals`] value stores up to `MAX_K` terminal indices in 128 bits.
//! Each terminal occupies a fixed number of bits (`bits`, <= 12 for
//! `MAX_K = 10`), determined by the maximum terminal index of the grammar.
//! The highest 8 bits of the integer hold metadata: the upper nibble is the
//! per-terminal bit count, the lower nibble is the number of stored terminals
//! (`next_index`).
//!
//! Special values inside a terminal field:
//!
//! - epsilon is stored as the all-bits-set value of the field (`mask`).
//! - The end-of-input marker is terminal index 0 ([`EOI`]); nothing can be
//!   pushed after it and a tuple ending with it is always k-complete.
//!
//! A [`KTuple`] wraps a terminal sequence with the k-completeness state
//! ([`TerminalString::Incomplete`] / [`TerminalString::Complete`]) and the
//! lookahead size `k` it was built for.

use std::fmt::{Debug, Display, Error, Formatter};

use super::compiled_terminal::{CompiledTerminal, EPS, INVALID};
use super::MAX_K;
use crate::grammar::{TerminalIndex, BLOCK_COMMENT, EOI, LINE_COMMENT, NEW_LINE, WHITESPACE};

/// When storing `MAX_K` terminals in 128 bits, the maximum number of bits
/// used per terminal is 128 / 10 = 12.
const MAX_BITS: u8 = (std::mem::size_of::<u128>() * 8) as u8 / MAX_K as u8;

/// A collection of terminals.
///
/// See the module documentation for the bit layout.
#[derive(Clone, Copy, Default, Hash, Eq, PartialEq)]
pub struct Terminals {
    t: u128,
}

impl Terminals {
    /// Creates a new, empty item.
    ///
    /// `max_terminal_index` is the largest terminal index of the grammar;
    /// the per-terminal bit count is derived from it.
    pub fn new(max_terminal_index: usize) -> Self {
        // max_terminal_index + 1: we also need to store EPS.
        let bits = (max_terminal_index + 1).ilog2() as u8 + 1;
        if bits > MAX_BITS {
            panic!("Need {bits} bits per terminal, max is {MAX_BITS}");
        }
        let mut this = Self { t: 0 };
        this.set_bits(bits);
        this
    }

    /// Creates a new item with epsilon semantic: a single epsilon terminal.
    pub fn eps(max_terminal_index: usize) -> Self {
        let mut t = Self::new(max_terminal_index);
        t.set(0, CompiledTerminal(EPS));
        t.set_next_index(1);
        t
    }

    /// Creates a new item with end-of-input semantic: a single `EOI`
    /// terminal. Such a tuple can't be extended.
    pub fn end(max_terminal_index: usize) -> Self {
        let mut t = Self::new(max_terminal_index);
        // The lowest field is already 0 == EOI.
        t.set_next_index(1);
        t
    }

    /// Creates a new object with at most `k` terminals from another object.
    #[must_use]
    pub fn of(k: usize, other: Self) -> Self {
        let bits = other.bits();
        let mask = other.mask();
        let i = other.k_len(k) as u8;
        let mut copy_mask = 0u128;
        (0..i).for_each(|_| {
            copy_mask <<= bits as usize;
            copy_mask |= mask;
        });
        let t = other.t & copy_mask;
        let mut t = Self { t };
        t.set_bits(bits);
        t.set_next_index(i);
        t
    }

    /// Returns the number of stored terminals.
    #[inline]
    pub fn len(&self) -> usize {
        self.next_index() as usize
    }

    /// Checks if the collection is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.next_index() == 0
    }

    /// Returns the index of the next insertion (lower metadata nibble).
    #[inline]
    pub fn next_index(&self) -> u8 {
        ((self.t & 0x0F00_0000_0000_0000_0000_0000_0000_0000) >> 120) as u8
    }

    /// Sets the index of the next insertion.
    #[inline]
    fn set_next_index(&mut self, i: u8) {
        self.t &= 0xF0FF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
        self.t |= (i as u128) << 120;
    }

    /// Increments the index of the next insertion.
    #[inline]
    pub fn inc_index(&mut self) {
        let i = self
            .next_index()
            .checked_add(1)
            .expect("next_index overflow");
        debug_assert!(i <= MAX_K as u8, "next_index exceeds MAX_K");
        self.t &= 0xF0FF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
        self.t |= (i as u128) << 120;
    }

    /// Returns the number of bits used per terminal (upper metadata nibble).
    #[inline]
    pub fn bits(&self) -> u8 {
        ((self.t & 0xF000_0000_0000_0000_0000_0000_0000_0000) >> 124) as u8
    }

    /// Sets the number of bits used per terminal.
    #[inline]
    fn set_bits(&mut self, bits: u8) {
        self.t &= 0x0FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
        self.t |= (bits as u128) << 124;
        debug_assert_ne!(self.bits(), 0, "Bits must not be 0");
    }

    /// Returns the mask used to extract a terminal from the packed integer:
    /// 2^bits - 1.
    #[inline]
    pub fn mask(&self) -> u128 {
        !(!0u128 << self.bits())
    }

    /// Returns the last terminal, if any.
    #[must_use]
    fn last(&self) -> Option<CompiledTerminal> {
        if self.is_empty() {
            None
        } else {
            self.get(self.next_index() as usize - 1)
        }
    }

    /// Checks if the collection is k-complete: not epsilon and either has
    /// `k` terminals or ends with EOI.
    pub fn is_k_complete(&self, k: usize) -> bool {
        !self.is_eps() && (self.len() >= k || self.last().is_some_and(|t| t.is_end()))
    }

    /// Returns the number of terminals that contribute to a lookahead of
    /// size `k`.
    #[must_use]
    pub fn k_len(&self, k: usize) -> usize {
        std::cmp::min(self.len(), k)
    }

    /// Clears the collection, retaining the bit count.
    pub fn clear(&mut self) {
        let bits = self.bits();
        self.t = 0;
        self.set_bits(bits);
    }

    /// Concatenates another collection with respect to k-concatenation.
    ///
    /// Rules (all with respect to the lookahead size `k`):
    ///
    /// - `w + epsilon = w` and `w + empty = w`
    /// - `epsilon + w = w`
    /// - `k: w = k: (w + x)` -- a k-complete tuple is unchanged
    /// - otherwise the terminals are merged up to length `k`
    pub fn k_concat(mut self, other: &Self, k: usize) -> Self {
        debug_assert!(
            other.bits() == self.bits(),
            "Bits must be the same, self:({self:?}) != other:({other:?})"
        );

        if other.is_eps() || other.is_empty() {
            // w + epsilon = w
            return self;
        }

        if self.is_eps() {
            // epsilon + w = w
            self.clear();
        }

        if self.is_k_complete(k) {
            // k: w = k: (w + x)
            return self;
        }

        let my_k_len = self.k_len(k);
        let other_len = other.k_len(k);
        let to_take = std::cmp::min(k - my_k_len, other_len);
        debug_assert!(to_take > 0, "to_take == 0");
        if to_take == 0 {
            return self;
        }

        let bits = self.bits();
        // Mask `other` down to `to_take` terminals and shift it behind
        // self's terminals.
        let value =
            (other.t & !(!0u128 << (to_take * bits as usize))) << (my_k_len * bits as usize);
        self.t |= value;
        let new_index = (my_k_len + to_take) as u8;
        debug_assert!(new_index <= MAX_K as u8, "next_index exceeds MAX_K");
        self.set_next_index(new_index);
        self
    }

    /// Adds a new terminal if the maximum size is not reached yet and the
    /// last terminal is not EOI.
    pub fn push(&mut self, t: CompiledTerminal) -> Result<(), String> {
        if self.next_index() >= MAX_K as u8 {
            return Err("Maximum number of terminals reached".to_owned());
        }
        if matches!(self.last(), Some(CompiledTerminal(EOI))) {
            return Ok(());
        }
        debug_assert_ne!(t.0, INVALID, "Invalid terminal");
        self.set(self.next_index().into(), t);
        self.inc_index();
        Ok(())
    }

    /// Checks if the collection is exactly one epsilon terminal.
    #[inline]
    pub fn is_eps(&self) -> bool {
        if self.next_index() != 1 {
            return false;
        }
        let mask = self.mask();
        (self.t & mask) == mask
    }

    /// Returns an iterator over the terminals.
    pub fn iter(&self) -> TermIt {
        TermIt::new(*self)
    }

    /// Returns the terminal at position `i`, or `None`.
    pub fn get(&self, i: usize) -> Option<CompiledTerminal> {
        if i < self.next_index() as usize {
            let mut terminal_index = (self.t >> (i * self.bits() as usize)) & self.mask();
            if terminal_index == self.mask() {
                // epsilon is stored as the all-bits-set value of the field.
                terminal_index = EPS as u128;
            }
            Some(CompiledTerminal(terminal_index as TerminalIndex))
        } else {
            None
        }
    }

    /// Sets the terminal at position `i`.
    pub fn set(&mut self, i: usize, t: CompiledTerminal) {
        let terminal_mask = self.mask();
        debug_assert!(
            t.0 <= terminal_mask as TerminalIndex || t.0 == EPS as TerminalIndex,
            "Terminal index {} out of range",
            t.0
        );
        debug_assert_ne!(t.0, INVALID, "Invalid terminal");
        let bits = self.bits() as usize;
        let v = (t.0 as u128 & terminal_mask) << (i * bits);
        let mask = !(terminal_mask << (i * bits));
        self.t &= mask;
        self.t |= v;
    }
}

impl Ord for Terminals {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match self.next_index().cmp(&other.next_index()) {
            std::cmp::Ordering::Less => std::cmp::Ordering::Less,
            std::cmp::Ordering::Equal => {
                <&Self as Into<u128>>::into(self).cmp(&<&Self as Into<u128>>::into(other))
            }
            std::cmp::Ordering::Greater => std::cmp::Ordering::Greater,
        }
    }
}

impl PartialOrd for Terminals {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Display for Terminals {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(
            f,
            "[{}(i{})]",
            (0..self.next_index())
                .map(|i| format!("{}", self.get(i as usize).unwrap()))
                .collect::<Vec<String>>()
                .join(", "),
            self.next_index(),
        )
    }
}

/// Used for comparison in the [`Ord`] implementation.
impl From<&Terminals> for u128 {
    fn from(t: &Terminals) -> Self {
        // Mask out the metadata bits.
        t.t & !(!0u128 << (t.next_index() * t.bits()) as usize)
    }
}

impl Extend<CompiledTerminal> for Terminals {
    fn extend<I: IntoIterator<Item = CompiledTerminal>>(&mut self, iter: I) {
        for t in iter {
            let _ = self.push(t);
        }
    }
}

impl Extend<TerminalIndex> for Terminals {
    fn extend<I: IntoIterator<Item = TerminalIndex>>(&mut self, iter: I) {
        for t in iter {
            let _ = self.push(CompiledTerminal(t));
        }
    }
}

impl Debug for Terminals {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "0b{:b}, i:{}, bits:0x{:x}, mask:0x{:x}",
            self.t,
            self.next_index(),
            self.bits(),
            self.mask()
        )
    }
}

/// Iterator over the terminals of a [`Terminals`] value; yields terminal
/// indices (with epsilon mapped to [`EPS`]).
#[derive(Debug)]
pub struct TermIt {
    t: Terminals,
    i: usize,
    bits: usize,
    mask: u128,
    len: usize,
}

impl TermIt {
    fn new(t: Terminals) -> Self {
        Self {
            t,
            i: 0,
            bits: t.bits() as usize,
            mask: t.mask(),
            len: t.next_index() as usize,
        }
    }
}

impl Iterator for TermIt {
    type Item = TerminalIndex;

    fn next(&mut self) -> Option<Self::Item> {
        if self.i < self.len {
            let t = self.t.t & self.mask;
            // Prepare for the next iteration.
            self.t.t >>= self.bits;
            self.i += 1;

            if t == self.mask {
                // epsilon is stored as the all-bits-set value of the field.
                Some(EPS)
            } else {
                Some(t as TerminalIndex)
            }
        } else {
            None
        }
    }
}

/// A terminal string with k-completeness state.
#[derive(Clone, Copy, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub enum TerminalString {
    /// Incomplete sequence.
    Incomplete(Terminals),
    /// k-complete sequence.
    Complete(Terminals),
}

impl TerminalString {
    /// Returns the length of the sequence.
    pub fn len(&self) -> usize {
        self.inner().len()
    }

    /// Checks if the sequence is empty.
    pub fn is_empty(&self) -> bool {
        self.inner().is_empty()
    }

    /// Checks if the sequence is k-complete.
    pub fn is_k_complete(&self) -> bool {
        matches!(self, Self::Complete(_))
    }

    /// Checks if the inner sequence is k-complete for `k`.
    pub fn is_complete(&self, k: usize) -> bool {
        self.inner().is_k_complete(k)
    }

    /// Changes the state to k-complete.
    pub fn make_complete(self) -> Self {
        if let Self::Incomplete(e) = self {
            Self::Complete(e)
        } else {
            self
        }
    }

    /// Revokes the k-complete state.
    pub fn make_incomplete(self) -> Self {
        if let Self::Complete(e) = self {
            Self::Incomplete(e)
        } else {
            self
        }
    }

    /// Clears the sequence.
    pub fn clear(self) -> Self {
        let mut inner = match self {
            Self::Incomplete(t) | Self::Complete(t) => t,
        };
        inner.clear();
        Self::Incomplete(inner)
    }

    /// Returns the inner sequence.
    pub fn inner(&self) -> &Terminals {
        match self {
            Self::Incomplete(v) => v,
            Self::Complete(v) => v,
        }
    }

    /// Checks if the sequence is epsilon.
    pub fn is_eps(&self) -> bool {
        match self {
            Self::Incomplete(v) => v.is_eps(),
            Self::Complete(_) => false,
        }
    }

    /// Pushes a new terminal; switches to the k-complete state if reached.
    pub fn push(&mut self, t: CompiledTerminal, k: usize) -> Result<(), String> {
        match self {
            Self::Incomplete(v) => {
                v.push(t)?;
                if v.is_k_complete(k) {
                    *self = Self::Complete(*v);
                }
            }
            Self::Complete(_) => {}
        }
        Ok(())
    }

    /// Concatenates with another sequence while consuming self. A k-complete
    /// sequence is unchanged.
    pub fn k_concat(self, other: &Self, k: usize) -> Self {
        match self {
            Self::Incomplete(v) => {
                let terminals = v.k_concat(other.inner(), k);
                if terminals.is_k_complete(k) {
                    TerminalString::Complete(terminals)
                } else {
                    TerminalString::Incomplete(terminals)
                }
            }
            Self::Complete(_) => self,
        }
    }
}

impl Display for TerminalString {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        match self {
            Self::Incomplete(v) => write!(f, "Incomplete({v})"),
            Self::Complete(v) => write!(f, "Complete  ({v})"),
        }
    }
}

impl Debug for TerminalString {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        match self {
            Self::Incomplete(v) => write!(f, "Incomplete({v:?})"),
            Self::Complete(v) => write!(f, "Complete  ({v:?})"),
        }
    }
}

/// A single k-tuple: a terminal string of length at most `k` with the
/// lookahead size it was built for.
#[derive(Clone, Copy, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct KTuple {
    /// The sequence of terminals.
    terminals: TerminalString,
    /// The lookahead size.
    k: usize,
}

impl KTuple {
    /// Creates a k-tuple from a slice of terminal indices, truncated to `k`.
    pub fn from_indices(k: usize, max_terminal_index: usize, terminals: &[TerminalIndex]) -> Self {
        let mut ts = Terminals::new(max_terminal_index);
        ts.extend(terminals.iter().take(k).copied());
        Self::with_terminals(ts, k)
    }

    /// Creates a k-tuple from compiled terminals, truncated to `k`.
    pub fn from_compiled(
        k: usize,
        max_terminal_index: usize,
        terminals: &[CompiledTerminal],
    ) -> Self {
        let mut ts = Terminals::new(max_terminal_index);
        ts.extend(terminals.iter().take(k).copied());
        Self::with_terminals(ts, k)
    }

    /// Creates a k-tuple wrapping an existing [`Terminals`] value, setting
    /// the k-completeness state from `k`.
    pub fn with_terminals(ts: Terminals, k: usize) -> Self {
        let terminals = if ts.is_k_complete(k) {
            TerminalString::Complete(ts)
        } else {
            TerminalString::Incomplete(ts)
        };
        Self { terminals, k }
    }

    /// Creates a k-tuple from another [`Terminals`] value truncated to `k`.
    pub fn of(t: Terminals, k: usize) -> Self {
        Self::with_terminals(Terminals::of(k, t), k)
    }

    /// Creates the epsilon k-tuple.
    pub fn epsilon(k: usize, max_terminal_index: usize) -> Self {
        Self {
            terminals: TerminalString::Incomplete(Terminals::eps(max_terminal_index)),
            k,
        }
    }

    /// Creates the end-of-input k-tuple (always k-complete).
    pub fn end(k: usize, max_terminal_index: usize) -> Self {
        Self {
            terminals: TerminalString::Complete(Terminals::end(max_terminal_index)),
            k,
        }
    }

    /// Adds a new terminal to self while consuming self.
    pub fn push(&mut self, t: CompiledTerminal) -> Result<(), String> {
        self.terminals.push(t, self.k)
    }

    /// Checks if self is epsilon.
    pub fn is_eps(&self) -> bool {
        self.terminals.is_eps()
    }

    /// Returns the length of the sequence.
    pub fn len(&self) -> usize {
        self.terminals.len()
    }

    /// Checks if the sequence is empty.
    pub fn is_empty(&self) -> bool {
        self.terminals.is_empty()
    }

    /// Returns the k-length of the sequence.
    pub fn k_len(&self, k: usize) -> usize {
        self.terminals.inner().k_len(k)
    }

    /// Checks if the sequence is k-complete.
    pub fn is_k_complete(&self) -> bool {
        self.terminals.is_k_complete()
    }

    /// Concatenates with another k-tuple with respect to `k`. The lookahead
    /// size `k` is preserved (parol shrinks it to the k-length; that quirk
    /// is intentionally not ported).
    pub fn k_concat(self, other: &Self, k: usize) -> Self {
        let terminals = self.terminals.k_concat(&other.terminals, k);
        Self { terminals, k }
    }

    /// Sets the lookahead size, re-deriving the k-completeness state.
    pub fn set_k(mut self, k: usize) -> Self {
        if self.terminals.is_complete(k) {
            self.terminals = self.terminals.make_complete();
        } else {
            self.terminals = self.terminals.make_incomplete();
        }
        self.k = k;
        self
    }

    /// Conversion to string with the help of the terminals slice.
    /// `terminals[i]` is the name of terminal index `i`.
    pub fn to_string(&self, terminals: &[String]) -> String {
        format!(
            "[{}]",
            self.terminals
                .inner()
                .iter()
                .map(|t| match t {
                    EOI => "$".to_owned(),
                    NEW_LINE => "NewLine".to_owned(),
                    WHITESPACE => "WhiteSpace".to_owned(),
                    LINE_COMMENT => "LineComment".to_owned(),
                    BLOCK_COMMENT => "BlockComment".to_owned(),
                    EPS => "\u{03B5}".to_owned(),
                    _ => terminals[t as usize].to_string(),
                })
                .collect::<Vec<String>>()
                .join(", ")
        )
    }

    /// Returns the lookahead size.
    #[inline]
    pub fn k(&self) -> usize {
        self.k
    }

    /// Returns the terminals.
    #[inline]
    pub fn terminals(&self) -> &Terminals {
        self.terminals.inner()
    }
}

impl Debug for KTuple {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(
            f,
            "[{:?}(i{})](k{})",
            self.terminals,
            self.terminals.inner().next_index(),
            self.k
        )
    }
}

impl Display for KTuple {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(
            f,
            "[{}(i{})](k{})",
            self.terminals,
            self.terminals.inner().next_index(),
            self.k
        )
    }
}

impl Extend<CompiledTerminal> for KTuple {
    fn extend<I: IntoIterator<Item = CompiledTerminal>>(&mut self, iter: I) {
        if !self.terminals.is_k_complete() {
            for t in iter.into_iter().take(self.k - self.len()) {
                let _ = self.push(t);
            }
        }
    }
}

impl Extend<TerminalIndex> for KTuple {
    fn extend<I: IntoIterator<Item = TerminalIndex>>(&mut self, iter: I) {
        if !self.terminals.is_k_complete() {
            for t in iter.into_iter().take(self.k - self.len()) {
                let _ = self.push(CompiledTerminal(t));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MTIX: usize = 100; // max terminal index; 8 bits per terminal

    fn term(terminals: &[TerminalIndex]) -> Terminals {
        let mut t = Terminals::new(MTIX);
        t.extend(terminals.iter().copied());
        t
    }

    #[test]
    fn test_empty_terminals() {
        let t = Terminals::new(MTIX);
        assert!(t.is_empty());
        assert!(!t.is_eps());
        assert_eq!(0, t.len());
        assert_eq!(None, t.get(0));
        assert_eq!(0, t.iter().count());
    }

    #[test]
    fn test_eps_terminals() {
        let t = Terminals::eps(MTIX);
        assert!(!t.is_empty());
        assert_eq!(1, t.len());
        assert!(t.is_eps());
        assert_eq!(Some(CompiledTerminal(EPS)), t.get(0));
        assert_eq!(None, t.get(1));
        assert_eq!(vec![EPS], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_end_terminals() {
        let t = Terminals::end(MTIX);
        assert!(!t.is_empty());
        assert_eq!(1, t.len());
        assert!(!t.is_eps());
        assert!(t.is_k_complete(5));
        assert_eq!(Some(CompiledTerminal(EOI)), t.get(0));
    }

    #[test]
    fn test_push_and_get() {
        let mut t = Terminals::new(MTIX);
        t.push(CompiledTerminal(7)).unwrap();
        t.push(CompiledTerminal(42)).unwrap();
        assert_eq!(2, t.len());
        assert_eq!(Some(CompiledTerminal(7)), t.get(0));
        assert_eq!(Some(CompiledTerminal(42)), t.get(1));
        assert_eq!(None, t.get(2));
        assert!(!t.is_k_complete(3));
        t.push(CompiledTerminal(9)).unwrap();
        assert!(t.is_k_complete(3));
    }

    #[test]
    fn test_push_after_end_is_noop() {
        let mut t = Terminals::end(MTIX);
        t.push(CompiledTerminal(1)).unwrap();
        assert_eq!(1, t.len());
        assert_eq!(Some(CompiledTerminal(EOI)), t.get(0));
    }

    #[test]
    fn test_iter() {
        let t = term(&[7, 42, 99]);
        assert_eq!(vec![7, 42, 99], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_k_concat_eps_eps() {
        let t = Terminals::eps(MTIX).k_concat(&Terminals::eps(MTIX), 5);
        assert!(t.is_eps());
    }

    #[test]
    fn test_k_concat_terminal_eps() {
        let t = term(&[1]).k_concat(&Terminals::eps(MTIX), 5);
        assert_eq!(vec![1], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_k_concat_eps_terminal() {
        let t = Terminals::eps(MTIX).k_concat(&term(&[1]), 5);
        assert_eq!(vec![1], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_k_concat_truncates_at_k() {
        // k = 1: [a] + [b] = [a]
        let t = term(&[1]).k_concat(&term(&[2]), 1);
        assert_eq!(vec![1], t.iter().collect::<Vec<_>>());
        // k = 2: [a] + [b] = [ab]
        let t = term(&[1]).k_concat(&term(&[2]), 2);
        assert_eq!(vec![1, 2], t.iter().collect::<Vec<_>>());
        // k = 5: [1,2,3] + [4,5,6] = [1,2,3,4,5]
        let t = term(&[1, 2, 3]).k_concat(&term(&[4, 5, 6]), 5);
        assert_eq!(vec![1, 2, 3, 4, 5], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_k_concat_complete_preserved() {
        let end = Terminals::end(MTIX);
        let t = end.k_concat(&term(&[1, 2]), 2);
        assert!(t.is_k_complete(2));
        assert_eq!(1, t.len());
        assert_eq!(Some(CompiledTerminal(EOI)), t.get(0));
    }

    #[test]
    fn test_terminals_of_truncates() {
        let t = term(&[1, 2, 3, 4, 5]);
        let t = Terminals::of(2, t);
        assert_eq!(vec![1, 2], t.iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_terminals_ord() {
        let a = term(&[1, 2]);
        let b = term(&[1, 3]);
        let c = term(&[1]);
        assert!(c < a);
        assert!(a < b);
    }

    #[test]
    fn test_k_tuple_states() {
        // k = 2
        let eps = KTuple::epsilon(2, MTIX);
        assert!(eps.is_eps());
        assert!(!eps.is_k_complete());

        let end = KTuple::end(2, MTIX);
        assert!(end.is_k_complete());

        let incomplete = KTuple::from_indices(2, MTIX, &[1]);
        assert!(!incomplete.is_k_complete());
        let complete = KTuple::from_indices(2, MTIX, &[1, 2]);
        assert!(complete.is_k_complete());
    }

    #[test]
    fn test_k_tuple_k_concat() {
        // epsilon + [a] = [a]
        let eps = KTuple::epsilon(2, MTIX);
        let a = KTuple::from_indices(2, MTIX, &[1]);
        let r = eps.k_concat(&a, 2);
        assert_eq!(vec![1], r.terminals().iter().collect::<Vec<_>>());

        // [a] + [b] = [ab], k-complete at k = 2
        let b = KTuple::from_indices(2, MTIX, &[2]);
        let r = a.k_concat(&b, 2);
        assert!(r.is_k_complete());
        assert_eq!(vec![1, 2], r.terminals().iter().collect::<Vec<_>>());

        // Complete tuples short-circuit.
        let r2 = r.k_concat(&a, 2);
        assert_eq!(vec![1, 2], r2.terminals().iter().collect::<Vec<_>>());
    }

    #[test]
    fn test_k_tuple_to_string() {
        let names: Vec<String> = (0..10).map(|i| format!("T{i}")).collect();
        let t = KTuple::from_indices(3, 9, &[7, 8]);
        assert_eq!("[T7, T8]", t.to_string(&names));
        let t = KTuple::end(3, 9);
        assert_eq!("[$]", t.to_string(&names));
        let t = KTuple::epsilon(3, 9);
        assert_eq!("[\u{03B5}]", t.to_string(&names));
    }
}
