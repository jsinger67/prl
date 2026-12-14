//! Error types for scanning and parsing.
//!
//! All error types are dependency-free and carry enough location information
//! for good diagnostics.

use std::fmt::{self, Display, Formatter};

use crate::location::Location;
use crate::token::Token;

/// A lexing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexerError {
    /// No terminal pattern matched at the given offset.
    NoMatch {
        /// Byte offset where the error occurred.
        offset: usize,
        /// The offending text (the first character, if any).
        text: String,
    },
    /// The lookahead index exceeds the lookahead limit k.
    LookaheadExceedsMaximum,
    /// The lookahead index exceeds the token buffer length.
    LookaheadExceedsBufferLength,
    /// A token was expected, but the token buffer was empty.
    TokenBufferEmpty,
    /// An internal inconsistency was detected.
    InternalError(String),
}

impl Display for LexerError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            LexerError::NoMatch { offset, text } => {
                write!(
                    f,
                    "Lexer error at offset {}: no terminal matches \"{}\"",
                    offset, text
                )
            }
            LexerError::LookaheadExceedsMaximum => write!(f, "Lookahead exceeds its maximum"),
            LexerError::LookaheadExceedsBufferLength => {
                write!(f, "Lookahead exceeds token buffer length")
            }
            LexerError::TokenBufferEmpty => write!(f, "No valid token read"),
            LexerError::InternalError(message) => write!(f, "{}", message),
        }
    }
}

impl std::error::Error for LexerError {}

/// A syntax error with location information.
#[derive(Debug, Clone)]
pub struct SyntaxError {
    /// Human-readable description of the expected input.
    pub message: String,
    /// Location of the error.
    pub location: Location,
    /// The token that caused the error, if any.
    pub token: Option<String>,
}

impl Display for SyntaxError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.token {
            Some(tok) => write!(f, "{} at {}: found {}", self.message, self.location, tok),
            None => write!(f, "{} at {}", self.message, self.location),
        }
    }
}

impl std::error::Error for SyntaxError {}

/// Errors that can occur while parsing.
#[derive(Debug)]
pub enum ParserError<'t> {
    /// A syntax error was detected.
    SyntaxError(SyntaxError),
    /// A lexing error was detected.
    LexerError(LexerError),
    /// The maximum parsing depth was exceeded (possible grammar problem).
    MaxParsingDepthExceeded {
        /// The depth at which the limit was hit.
        depth: usize,
    },
    /// The lookahead DFA could not resolve a production.
    LookaheadError {
        /// The non-terminal that could not be resolved.
        non_terminal: String,
        /// Terminal kinds seen in the lookahead buffer.
        lookahead: Vec<crate::token::TerminalIndex>,
    },
    /// Unexpected token in generated parser data.
    DataError(String),
    /// The parser stopped before all input was consumed.
    UnprocessedInput {
        /// A description of the token where the input ended.
        token: String,
    },
    /// A token was reported that the parser did not expect.
    UnexpectedToken {
        /// The token found.
        token: Token<'t>,
        /// What was expected instead.
        expected: String,
    },
}

impl Display for ParserError<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            ParserError::SyntaxError(e) => write!(f, "{}", e),
            ParserError::LexerError(e) => write!(f, "{}", e),
            ParserError::MaxParsingDepthExceeded { depth } => {
                write!(f, "Maximum parsing depth of {} exceeded", depth)
            }
            ParserError::LookaheadError {
                non_terminal,
                lookahead,
            } => {
                write!(
                    f,
                    "No lookahead decision for non-terminal '{}'; lookahead buffer: {:?}",
                    non_terminal, lookahead
                )
            }
            ParserError::DataError(msg) => write!(f, "Parser data error: {}", msg),
            ParserError::UnprocessedInput { token } => {
                write!(
                    f,
                    "Parser stopped before all input was consumed; found {}",
                    token
                )
            }
            ParserError::UnexpectedToken { token, expected } => {
                write!(
                    f,
                    "Unexpected token \"{}\" ({}), expected {}",
                    token.text,
                    token.kind_name(&[]),
                    expected
                )
            }
        }
    }
}

impl std::error::Error for ParserError<'_> {}

/// The result type used across the runtime.
pub type Result<T> = std::result::Result<T, ParserError<'static>>;
