//! `prl` — an LL(k) parser generator for Rust.
//!
//! This crate reads a grammar description file (`.par`, Yacc/Bison-like
//! syntax with EBNF extensions) and generates a complete parser:
//!
//! - A DFA-based scanner (lexer)
//! - An LL(k) parser with lookahead decision automata
//! - Semantic action traits for building ASTs
//!
//! The generated code depends on `prl_runtime`.
//!
//! Modules:
//!
//! - [`analysis`]: grammar analysis (FIRST(k), FOLLOW(k) computation)
//! - [`builder`]: public build API for regenerating parsers from `build.rs`
//! - [`generators`]: code generation (Cfg to LL(k) parser sources)
//! - [`grammar`]: grammar data structures (Cfg, Symbol, Production)
//! - [`par_parser`]: hand-written parser for `.par` grammar files
//! - [`scanner`]: scanner compilation (regex patterns to DFA tables)

pub mod analysis;
pub mod builder;
pub mod conversions;
pub mod generators;
pub mod grammar;
pub mod par_parser;
pub mod scanner;
