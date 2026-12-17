//! Grammar data structures — the internal representation used by analysis
//! and code generation.
//!
//! The `.par` AST ([`crate::par_parser::ast`]) is transformed into a [`Cfg`]
//! by [`transform::build_cfg`], which performs:
//!
//! - Terminal collection and deduplication (parol-compatible index layout:
//!   0 = EOI, 1 = NEW_LINE, 2 = WHITESPACE, 3 = LINE_COMMENT,
//!   4 = BLOCK_COMMENT, user terminals from 5)
//! - Non-terminal collection (start symbol first, then first-appearance order)
//! - EBNF expansion following parol's model:
//!   - `( A | B )` → auxiliary `{Lhs}Group` non-terminal (inlined if single)
//!   - `[ X ]` → `{Lhs}Opt` with `Option<T>::Some` / `Option<T>::None`;
//!     multi-alternative bodies (`[ A | B ]`) are lifted into an inner group
//!     so the option has exactly one `Some` production
//!   - `{ X }` → `{Lhs}List` with `Vec<T>::Push` / `Vec<T>::New`; likewise
//!     lifted for multi-alternative bodies (`{ A | B }`)
//! - Scanner state collection

pub mod left_factoring;
pub mod transform;

/// Index type for terminals.
pub type TerminalIndex = u16;
/// Index type for non-terminals.
pub type NonTerminalIndex = u16;
/// Index type for productions.
pub type ProductionIndex = u32;

/// A position within a [`Cfg`]: a production index and a symbol index.
///
/// `sy_index == 0` denotes the LHS of the production; `sy_index > 0` denotes
/// the RHS symbol at index `sy_index - 1` (parol-compatible convention).
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq, Ord, PartialOrd)]
pub struct Pos {
    /// Index of the production.
    pub pr_index: ProductionIndex,
    /// Index of the symbol within the production (0 = LHS).
    pub sy_index: u16,
}

impl Pos {
    /// Creates a new position.
    pub const fn new(pr_index: ProductionIndex, sy_index: u16) -> Self {
        Self { pr_index, sy_index }
    }
}

// Reserved terminal indices (parol-compatible layout).
/// End-of-input marker.
pub const EOI: TerminalIndex = 0;
/// Newline terminal (auto-generated unless `%auto_newline_off`).
pub const NEW_LINE: TerminalIndex = 1;
/// Whitespace terminal (auto-generated unless `%auto_ws_off`).
pub const WHITESPACE: TerminalIndex = 2;
/// Line comment terminal (from `%line_comment`).
pub const LINE_COMMENT: TerminalIndex = 3;
/// Block comment terminal (from `%block_comment`).
pub const BLOCK_COMMENT: TerminalIndex = 4;
/// First index for user-defined terminals.
pub const FIRST_USER_TERMINAL: TerminalIndex = 5;

/// Default pattern for the newline terminal.
pub const NEW_LINE_PATTERN: &str = r"\r\n|\r|\n";
/// Default pattern for the whitespace terminal.
///
/// Semantics: matches any Unicode whitespace character except `\r` and `\n`
/// (newlines are handled by the newline terminal). The literal pattern is
/// inherited verbatim from parol_runtime's `WHITESPACE_TOKEN` for grammar
/// compatibility; prl's own DFA lexer will match the character set directly
/// instead of parsing this pattern.
pub const WHITESPACE_PATTERN: &str = r"[\s--\r\n]+";

/// A context-free grammar.
#[derive(Debug, Clone, Default)]
pub struct Cfg {
    /// The start non-terminal index.
    pub start: NonTerminalIndex,
    /// All productions (each production is a single alternative).
    pub productions: Vec<Production>,
    /// Terminals, indexed by [`TerminalIndex`].
    pub terminals: Vec<Terminal>,
    /// Non-terminals, indexed by [`NonTerminalIndex`].
    pub nonterminals: Vec<NonTerminal>,
    /// Scanner state definitions.
    pub scanner_states: Vec<ScannerState>,
    /// `%nt_type` declarations: non-terminal name → user type path.
    pub nt_types: Vec<(String, String)>,
    /// `%t_type` declaration: user type for all terminals.
    pub t_type: Option<String>,
    /// `%user_type` declarations: name → type path.
    pub user_types: Vec<(String, String)>,
    /// `%allow_unmatched` directive: unmatched input is not a lexer error.
    pub allow_unmatched: bool,
}

/// A production: one alternative of a non-terminal.
#[derive(Debug, Clone)]
pub struct Production {
    /// Left-hand-side non-terminal index.
    pub lhs: NonTerminalIndex,
    /// Right-hand-side symbols. An empty RHS denotes ε.
    pub rhs: Vec<Symbol>,
    /// Semantic attributes, one entry per RHS symbol.
    pub attributes: Vec<SymbolAttribute>,
    /// Production-level attribute for Vec/Option expansion semantics.
    pub attribute: Option<ProdAttribute>,
}

/// A grammar symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Symbol {
    /// A terminal, referenced by terminal index.
    Terminal(TerminalIndex),
    /// A non-terminal, referenced by non-terminal index.
    NonTerminal(NonTerminalIndex),
    /// The empty symbol.
    Epsilon,
}

/// A production-level attribute from EBNF expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProdAttribute {
    /// `Vec<T>::Push` — the body of a repetition list.
    VecPush,
    /// `Vec<T>::New` — the empty case of a repetition list.
    VecNew,
    /// `Option<T>::Some` — the body of an optional.
    OptionSome,
    /// `Option<T>::None` — the empty case of an optional.
    OptionNone,
}

/// A reference-level attribute from EBNF expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefAttribute {
    /// The reference targets a repetition list (`Vec`).
    Vec,
    /// The reference targets an optional (`Option`).
    Option,
}

/// Semantic attributes attached to a symbol.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolAttribute {
    /// `^` — cut: the symbol is not propagated to the AST.
    pub cut: bool,
    /// `@name` — AST member name.
    pub member_name: Option<String>,
    /// `: TypePath` — user type.
    pub user_type: Option<String>,
    /// Reference attribute (Vec/Option) for non-terminal references.
    pub ref_attribute: Option<RefAttribute>,
    /// Lookahead condition attached to a terminal (`?=` / `?!`).
    pub lookahead: Option<LookaheadExpr>,
}

/// A lookahead condition on a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookaheadExpr {
    /// `true` for `?=` (positive), `false` for `?!` (negative).
    pub positive: bool,
    /// The pattern text.
    pub pattern: String,
    /// How the pattern is interpreted.
    pub kind: TerminalKind,
}

/// A terminal definition.
#[derive(Debug, Clone)]
pub struct Terminal {
    /// The pattern(s) of the terminal. More than one only for block comments
    /// (start and end pattern).
    pub patterns: Vec<String>,
    /// How the pattern is interpreted.
    pub kind: TerminalKind,
    /// The role of the terminal (reserved slots, user terminal, ...).
    pub role: TerminalRole,
    /// The declared name (terminal declarations are named productions).
    pub name: String,
    /// User type declared on the terminal (`: TypePath`).
    pub user_type: Option<String>,
    /// Scanner state indices this terminal is restricted to.
    /// Empty means "all states".
    pub states: Vec<usize>,
}

/// How a terminal pattern is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalKind {
    /// `"..."` — content passed verbatim to the regex engine.
    Legacy,
    /// `'...'` — content is literal text; meta characters are escaped.
    Raw,
    /// `/.../` — content passed verbatim to the regex engine.
    Regex,
}

/// The role of a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalRole {
    /// End of input (index 0).
    Eoi,
    /// Auto-generated newline terminal (index 1).
    NewLine,
    /// Auto-generated whitespace terminal (index 2).
    Whitespace,
    /// Line comment terminal (index 3).
    LineComment,
    /// Block comment terminal (index 4).
    BlockComment,
    /// A user-defined terminal (index ≥ 5).
    User,
}

impl TerminalRole {
    /// The reserved index for this role, if any.
    pub fn reserved_index(&self) -> Option<TerminalIndex> {
        match self {
            TerminalRole::Eoi => Some(EOI),
            TerminalRole::NewLine => Some(NEW_LINE),
            TerminalRole::Whitespace => Some(WHITESPACE),
            TerminalRole::LineComment => Some(LINE_COMMENT),
            TerminalRole::BlockComment => Some(BLOCK_COMMENT),
            TerminalRole::User => None,
        }
    }
}

/// A non-terminal.
#[derive(Debug, Clone)]
pub struct NonTerminal {
    /// The non-terminal name.
    pub name: String,
}

/// A scanner state definition.
#[derive(Debug, Clone, Default)]
pub struct ScannerState {
    /// The state name. `"INITIAL"` is the default initial state (index 0).
    pub name: String,
    /// State-switch directives triggered by terminals.
    pub transitions: Vec<StateTransition>,
    /// Terminals skipped in this state (`%skip`), by terminal index.
    pub skip: Vec<TerminalIndex>,
    /// Whether auto newline handling is off in this state.
    pub auto_newline_off: bool,
    /// Whether auto whitespace handling is off in this state.
    pub auto_ws_off: bool,
}

/// A scanner state switch triggered by a terminal.
#[derive(Debug, Clone)]
pub struct StateTransition {
    /// Terminal that triggers the switch, by index.
    pub trigger: TerminalIndex,
    /// What to do when the terminal is seen.
    pub action: StateSwitchAction,
}

/// The action of a state switch.
#[derive(Debug, Clone)]
pub enum StateSwitchAction {
    /// `%enter state`
    Enter(String),
    /// `%push state`
    Push(String),
    /// `%pop`
    Pop,
}
