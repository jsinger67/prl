//! Token type used by generated lexers and parsers.
//!
//! A [`Token`] borrows its text from the scanned input (`&'t str`) and is
//! cheap to copy. Tokens are numbered while scanning; whitespace and
//! newlines do not advance the number, so comments and user tokens stay
//! ordered relative to each other.

use crate::location::Location;
use std::fmt::{self, Display, Formatter};

/// Index type for tokens.
pub type TokenNumber = u32;

/// Index type for terminal symbols in generated parsers.
pub type TerminalIndex = u16;

/// Terminal index reserved for the end-of-input marker.
pub const EOI: TerminalIndex = 0;

/// Terminal index reserved for newline tokens.
pub const NEW_LINE: TerminalIndex = 1;

/// Terminal index reserved for whitespace tokens.
pub const WHITESPACE: TerminalIndex = 2;

/// Terminal index reserved for line comment tokens.
pub const LINE_COMMENT: TerminalIndex = 3;

/// Terminal index reserved for block comment tokens.
pub const BLOCK_COMMENT: TerminalIndex = 4;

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
    /// Sequential number of the token; whitespace and newlines do not count.
    pub number: TokenNumber,
    /// Set by the scanner when the token is to be skipped in the parser:
    /// the kind is a reserved skip role (whitespace, newline, comments) or
    /// listed in the current scanner state's skip list.
    pub skip: bool,
}

impl<'t> Token<'t> {
    /// Creates a new token (not skipped).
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
            skip: false,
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
