//! Parser for `.par` grammar files.
//!
//! Two frontends currently live here: the hand-written lexer and recursive-
//! descent parser (`lexer`/`parser`, still exported as [`parse_grammar`]) and
//! the bootstrapped parser generated from [`prl.par`](super) by prl itself
//! ([`bootstrap::parse_grammar`], validated against the old frontend by an
//! equivalence test). Once both agree on every fixture, the hand-written
//! frontend is dropped and `parse_grammar` switches to the generated one.

pub mod ast;
pub mod bootstrap;
pub(crate) mod generated;
pub mod lexer;
pub mod parser;

pub use ast::*;
pub use parser::{parse_grammar, ParseError};
