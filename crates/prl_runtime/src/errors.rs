//! Error types for scanning and parsing.
//!
//! All error types are dependency-free and carry enough location information
//! for good diagnostics.

use std::fmt::{self, Display, Formatter};

use crate::location::Location;
use crate::token::Token;

/// A lexing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexerError {
    /// Byte offset where the error occurred.
    pub offset: usize,
    /// The offending text.
    pub text: String,
    /// A description of the problem.
    pub message: String,
}

impl Display for LexerError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Lexer error at offset {}: {}", self.offset, self.message)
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
        /// Terminal names for diagnostics.
        terminal_names: Vec<String>,
    },
    /// Unexpected token in generated parser data.
    DataError(String),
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
                terminal_names,
            } => {
                write!(
                    f,
                    "No lookahead decision for non-terminal '{}' with terminals {:?}",
                    non_terminal, terminal_names
                )
            }
            ParserError::DataError(msg) => write!(f, "Parser data error: {}", msg),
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
