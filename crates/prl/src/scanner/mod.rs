//! Scanner compilation: grammar terminal patterns to DFA tables.
//!
//! The generated parsers use a DFA-based scanner at runtime (see
//! `prl_runtime::scanner`): baked transition tables plus a `classify`
//! function mapping each scanned character to a character class. This
//! module compiles the grammar's terminal patterns into exactly that form:
//!
//! 1. [`pattern`] converts each terminal pattern (parsed with
//!    `regex-syntax`, the same frontend scnr2 uses) into an internal AST.
//! 2. Character sets are collected globally and disjointified into classes
//!    shared by all scanner states.
//! 3. Each terminal becomes a Thompson NFA; all terminals of a scanner
//!    state are merged into one automaton (ties resolved by terminal index)
//!    and determinized + minimized into the baked table format.
//!
//! State switches (`%on terminals ... %enter/%push/%pop`) and per-state
//! skip lists map directly onto the runtime's `ScannerSwitch` /
//! `skip_tokens_by_state`.

pub mod classes;
pub mod compile;
pub mod nfa_dfa;
pub mod pattern;

pub use classes::{CharClass, ClassSet};
pub use compile::{compile_scanner, CompiledScanner, CompiledSwitch, CompiledSwitchAction};
pub use nfa_dfa::{CompiledDfa, Dfa, Edge, Label, DEAD_STATE, NOT_ACCEPTING};
pub use pattern::{RegexAst, compile_pattern};
