//! Parser for `.par` grammar files.
//!
//! This module contains a hand-written lexer and recursive-descent parser
//! that replaces parol's self-hosted parser (and its `syn` dependency).

pub mod ast;
pub mod lexer;
pub mod parser;

pub use ast::*;
pub use parser::{parse_grammar, ParseError};
