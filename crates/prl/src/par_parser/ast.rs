//! AST types for `.par` grammar files.
//!
//! This is the syntax-level representation produced by the hand-written
//! recursive-descent parser. It is later transformed into the internal
//! [`Cfg`](crate::grammar::Cfg) data structure (with EBNF flattening).

/// A terminal literal in a grammar file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Literal {
    /// `"..."` — a double-quoted string, escapes already resolved.
    String(String),
    /// `'...'` — a raw string, regex meta characters need no escaping.
    Raw(String),
    /// `/.../` — a regex literal, escapes already resolved.
    Regex(String),
}

impl Literal {
    /// Returns the pattern text without delimiters.
    pub fn pattern(&self) -> &str {
        match self {
            Literal::String(s) | Literal::Raw(s) | Literal::Regex(s) => s,
        }
    }
}

/// AST control attached to a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AstControl {
    /// `^` — cut: the symbol is not propagated to the AST.
    Cut,
    /// `@name` — member name in the generated AST.
    MemberName(String),
    /// `: TypePath` — user type for this symbol.
    UserType(String),
    /// `@name : TypePath` — member name plus user type.
    MemberWithUserType(String, String),
}

/// A lookahead condition on a terminal expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookahead {
    /// `?= literal` — positive lookahead.
    Positive(Literal),
    /// `?! literal` — negative lookahead.
    Negative(Literal),
}

/// A terminal expression: literal + optional lookahead + optional AST control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenExpr {
    /// The terminal literal.
    pub literal: Literal,
    /// Optional lookahead condition.
    pub lookahead: Option<Lookahead>,
    /// Optional AST control.
    pub control: Option<AstControl>,
}

/// A symbol on the right-hand side of a production.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Symbol {
    /// A non-terminal reference.
    NonTerminal {
        /// The non-terminal name.
        name: String,
        /// Optional AST control.
        control: Option<AstControl>,
    },
    /// A plain terminal.
    Token(TokenExpr),
    /// A terminal restricted to specific scanner states.
    TokenWithStates {
        /// Scanner state names this terminal belongs to.
        states: Vec<String>,
        /// The terminal expression.
        expr: Box<TokenExpr>,
    },
}

/// A factor: group, repetition, option, or symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Factor {
    /// `( ... )` — grouping.
    Group(Vec<Alternation>),
    /// `[ ... ]` — optional.
    Optional(Vec<Alternation>),
    /// `{ ... }` — repetition.
    Repeat(Vec<Alternation>),
    /// A plain symbol.
    Symbol(Symbol),
}

/// An alternation: a sequence of factors.
pub type Alternation = Vec<Factor>;

/// A production: `Lhs : Alternation | Alternation | ... ;`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Production {
    /// The left-hand-side non-terminal name.
    pub lhs: String,
    /// The alternatives.
    pub alternatives: Vec<Alternation>,
}

/// A scanner state definition: `%scanner Name { directives }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannerStateDef {
    /// The state name.
    pub name: String,
    /// The directives inside the state body.
    pub directives: Vec<ScannerDirective>,
}

/// Scanner directives found in the prolog or inside a scanner state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannerDirective {
    /// `%line_comment literal`
    LineComment(Literal),
    /// `%block_comment start end`
    BlockComment(Literal, Literal),
    /// `%auto_newline_off`
    AutoNewlineOff,
    /// `%auto_ws_off`
    AutoWsOff,
    /// `%skip ident, ...`
    Skip(Vec<String>),
    /// `%on terminals <switch>` — state switch triggered by terminals.
    On(Vec<String>, StateSwitchKind),
    /// `%allow_unmatched`
    AllowUnmatched,
}

/// A scanner state switch directive, including its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateSwitchKind {
    /// `%enter state`
    Enter(String),
    /// `%push state`
    Push(String),
    /// `%pop`
    Pop,
}

/// Type aliases declared in the prolog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeAliases {
    /// `%user_type name = path`
    pub user_types: Vec<(String, String)>,
    /// `%nt_type name@member = path`
    pub nt_types: Vec<(String, String)>,
    /// `%t_type path` — user type for all terminals.
    pub t_type: Option<String>,
}

/// A complete parsed grammar file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grammar {
    /// The start symbol (`%start`).
    pub start: String,
    /// `%title`.
    pub title: Option<String>,
    /// `%comment`.
    pub comment: Option<String>,
    /// `%grammar_type` — e.g. `"LL(k)"` or `"LALR(1)"`.
    pub grammar_type: Option<String>,
    /// Type aliases from the prolog.
    pub aliases: TypeAliases,
    /// Scanner directives from the prolog.
    pub directives: Vec<ScannerDirective>,
    /// Scanner state definitions.
    pub scanner_states: Vec<ScannerStateDef>,
    /// The productions.
    pub productions: Vec<Production>,
}
