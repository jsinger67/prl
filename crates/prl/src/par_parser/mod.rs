//! Parser for `.par` grammar files.
//!
//! The frontend is bootstrapped: [`parse_grammar`] runs the parser generated
//! from [`prl.par`](super) by prl itself (the auto adapter and its mapping to
//! the syntax-level AST live in [`bootstrap`]), mirroring parol's
//! self-hosting setup. Regenerate the artifacts with the command documented
//! in [`generated`].

pub mod ast;
pub mod bootstrap;
pub(crate) mod generated;

pub use ast::*;
pub use bootstrap::{parse_grammar, ParseError};
