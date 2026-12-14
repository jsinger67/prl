//! Token type used by generated lexers and parsers.
//!
//! A [`Token`] borrows its text from the scanned input (`&'t str`) and is
//! cheap to copy. Tokens are numbered while scanning; comments and skipped
//! tokens do not advance the number.

use crate::location::Location;
use std::fmt::{self, Display, Formatter};

/// Index type for tokens.
pub type TokenNumber = u32;

/// Index type for terminal symbols in generated parsers.
pub type TerminalIndex = u16;

/// Terminal index reserved for the end-of-input marker.
pub const EOI: TerminalIndex = 0;

/// First index usable for user-defined terminals.
/// Indices 1..=4 are reserved for whitespace, newline, and comment tokens
/// generated from the grammar directives.
pub const FIRST_USER_TERMINAL: TerminalIndex = 5;

/// A scanned token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token<'t> {
    /// The matched text, borrowed from the input.
    pub text: &'t str,
    /// The terminal index of this token (see the generated `TERMINAL_NAMES`).
    pub kind: TerminalIndex,
    /// Position of the token in the input.
    pub location: Location,
    /// Sequential number of the token; comments and skips do not count.
    pub number: TokenNumber,
}

impl<'t> Token<'t> {
    /// Creates a new token.
    pub fn new(
        text: &'t str,
        kind: TerminalIndex,
        location: Location,
        number: TokenNumber,
    ) -> Self {
        Self {
            text,
            kind,
            location,
            number,
        }
    }

    /// The name of the terminal kind, if names are available.
    pub fn kind_name(&self, names: &[&'static str]) -> &str {
        names
            .get(self.kind as usize)
            .copied()
            .unwrap_or("<unknown>")
    }
}

impl Display for Token<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.text)
    }
}
