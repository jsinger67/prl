//! Compiled terminal indices for k-tuple sets.

use crate::grammar::{TerminalIndex, EOI};
use std::fmt::{Display, Error, Formatter};

/// Epsilon terminal index: a k-tuple may contain ε, meaning "the empty
/// terminal string". Inside a packed k-tuple ε is stored as the all-bits-set
/// value of the terminal field (see [`crate::grammar`]'s `Terminals`).
pub const EPS: TerminalIndex = TerminalIndex::MAX;

/// Invalid terminal index, used as a placeholder and default value.
pub(crate) const INVALID: TerminalIndex = TerminalIndex::MAX - 1;

/// Internal data structure to represent a compiled terminal, i.e. a
/// [`TerminalIndex`].
#[derive(Default, Debug, Copy, Clone, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct CompiledTerminal(pub TerminalIndex);

impl CompiledTerminal {
    /// Creates a new item.
    #[inline]
    pub const fn new(t: TerminalIndex) -> Self {
        Self(t)
    }

    /// Returns true if this is the epsilon marker.
    #[inline]
    pub fn is_eps(&self) -> bool {
        self.0 == EPS
    }

    /// Returns true if this is the end-of-input marker.
    #[inline]
    pub fn is_end(&self) -> bool {
        self.0 == EOI
    }

    /// Returns true if this is the invalid placeholder.
    #[inline]
    pub fn is_inv(&self) -> bool {
        self.0 == INVALID
    }
}

impl AsRef<TerminalIndex> for CompiledTerminal {
    #[inline]
    fn as_ref(&self) -> &TerminalIndex {
        &self.0
    }
}

impl From<TerminalIndex> for CompiledTerminal {
    #[inline]
    fn from(t: TerminalIndex) -> Self {
        Self(t)
    }
}

impl Display for CompiledTerminal {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        write!(f, "{}", self.0)
    }
}
