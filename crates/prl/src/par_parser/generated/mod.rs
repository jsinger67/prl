//! Machine-generated bootstrap parser for `.par` grammar files.
//!
//! Generated from [`prl.par`](../prl.par) — the single source of truth for
//! prl's `.par` syntax — by prl itself (the generator, not this crate's
//! hand-written frontend). Do not edit these files; regenerate with:
//!
//! ```sh
//! cargo run -p prl --bin prl -- \
//!     -f crates/prl/src/par_parser/prl.par \
//!     -p crates/prl/src/par_parser/generated/parser.rs \
//!     -a crates/prl/src/par_parser/generated/grammar_trait.rs \
//!     -t Parol
//! ```
//!
//! The generated parser is self-contained (all grammar and scanner tables
//! baked in, depends only on `prl_runtime`). Semantic actions are collected
//! by [`grammar_trait::ParolGrammarAuto`], which wraps a
//! [`grammar_trait::ParolGrammarTrait`] implementation — see
//! [`crate::par_parser::bootstrap`] for the adapter that builds prl's
//! syntax-level [`Grammar`](crate::par_parser::ast::Grammar) AST.

pub(crate) mod grammar_trait;
pub(crate) mod parser;
