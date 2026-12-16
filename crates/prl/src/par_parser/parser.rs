//! Hand-written recursive-descent parser for `.par` grammar files.
//!
//! Parses the token stream produced by [`crate::par_parser::lexer::lex`] into the AST types
//! defined in [`crate::par_parser::ast`]. This replaces parol's self-hosted parser and removes
//! the `syn` dependency entirely.

use super::ast::*;
use super::lexer::{lex, Token, TokenKind};

/// A parse error with token position information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset where the error occurred.
    pub offset: usize,
    /// Description of the problem.
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "parse error at offset {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for ParseError {}

/// Parses a `.par` grammar file into a [`Grammar`] AST.
pub fn parse_grammar(input: &str) -> Result<Grammar, ParseError> {
    let tokens = lex(input).map_err(|e| ParseError {
        offset: e.offset,
        message: e.message,
    })?;
    let mut parser = Parser::new(tokens);
    parser.parse()
}

/// The recursive-descent parser state.
struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    /// Parses a complete grammar file.
    fn parse(&mut self) -> Result<Grammar, ParseError> {
        let mut grammar = Grammar::default();
        self.parse_prolog(&mut grammar)?;
        self.expect_percent_percent()?;
        self.parse_productions(&mut grammar)?;
        if !matches!(self.peek().kind, TokenKind::Eof) {
            return Err(self.error(format!(
                "unexpected token after productions: {}",
                self.peek().kind.describe()
            )));
        }
        Ok(grammar)
    }

    // ------------------------------------------------------------------
    // Prolog
    // ------------------------------------------------------------------

    fn parse_prolog(&mut self, grammar: &mut Grammar) -> Result<(), ParseError> {
        let mut saw_start = false;
        while !self.at(TokenKind::PercentPercent) && !self.at_eof() {
            match self.peek().kind.clone() {
                TokenKind::Directive("%start") => {
                    self.advance();
                    let name = self.expect_ident()?;
                    if saw_start {
                        return Err(self.error("duplicate %start declaration".to_string()));
                    }
                    saw_start = true;
                    grammar.start = name;
                }
                TokenKind::Directive("%title") => {
                    self.advance();
                    grammar.title = Some(self.expect_string()?);
                }
                TokenKind::Directive("%comment") => {
                    self.advance();
                    grammar.comment = Some(self.expect_string()?);
                }
                TokenKind::Directive("%user_type") => {
                    self.advance();
                    let name = self.expect_ident()?;
                    self.expect_token(TokenKind::Equ)?;
                    let path = self.expect_type_path()?;
                    grammar.aliases.user_types.push((name, path));
                }
                TokenKind::Directive("%nt_type") => {
                    self.advance();
                    let name = self.expect_ident()?;
                    // Optional @member name
                    if self.at(TokenKind::At) {
                        self.advance();
                        let _member = self.expect_ident()?;
                    }
                    self.expect_token(TokenKind::Equ)?;
                    let path = self.expect_type_path()?;
                    grammar.aliases.nt_types.push((name, path));
                }
                TokenKind::Directive("%t_type") => {
                    self.advance();
                    grammar.aliases.t_type = Some(self.expect_type_path()?);
                }
                TokenKind::Directive("%grammar_type") => {
                    self.advance();
                    grammar.grammar_type = Some(self.expect_literal()?.pattern().to_string());
                }
                TokenKind::Directive(d) if d.starts_with("%scanner") => {
                    // Scanner states may appear in the prolog
                    grammar.scanner_states.push(self.parse_scanner_state()?);
                }
                _ => {
                    // Scanner directive in prolog
                    if let Some(dir) = self.try_parse_scanner_directive()? {
                        grammar.directives.push(dir);
                    } else {
                        return Err(self.error(format!(
                            "unexpected token in prolog: {}",
                            self.peek().kind.describe()
                        )));
                    }
                }
            }
        }
        if !saw_start {
            return Err(self.error("missing %start declaration".to_string()));
        }
        Ok(())
    }

    /// Tries to parse a scanner directive; returns `None` if the current
    /// token does not start one.
    fn try_parse_scanner_directive(&mut self) -> Result<Option<ScannerDirective>, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Directive(d) => match d {
                "%line_comment" => {
                    self.advance();
                    Ok(Some(ScannerDirective::LineComment(self.expect_literal()?)))
                }
                "%block_comment" => {
                    self.advance();
                    let start = self.expect_literal()?;
                    let end = self.expect_literal()?;
                    Ok(Some(ScannerDirective::BlockComment(start, end)))
                }
                "%auto_newline_off" => {
                    self.advance();
                    Ok(Some(ScannerDirective::AutoNewlineOff))
                }
                "%auto_ws_off" => {
                    self.advance();
                    Ok(Some(ScannerDirective::AutoWsOff))
                }
                "%skip" => {
                    self.advance();
                    let list = self.parse_identifier_list()?;
                    Ok(Some(ScannerDirective::Skip(list)))
                }
                "%on" => {
                    self.advance();
                    let terminals = self.parse_identifier_list()?;
                    let switch = match self.peek().kind.clone() {
                        TokenKind::Directive("%enter") => {
                            self.advance();
                            let target = self.expect_ident()?;
                            StateSwitchKind::Enter(target)
                        }
                        TokenKind::Directive("%push") => {
                            self.advance();
                            let target = self.expect_ident()?;
                            StateSwitchKind::Push(target)
                        }
                        TokenKind::Directive("%pop") => {
                            self.advance();
                            StateSwitchKind::Pop
                        }
                        _ => {
                            return Err(
                                self.error("expected %enter, %push, or %pop after %on".to_string())
                            );
                        }
                    };
                    Ok(Some(ScannerDirective::On(terminals, switch)))
                }
                "%allow_unmatched" => {
                    self.advance();
                    Ok(Some(ScannerDirective::AllowUnmatched))
                }
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }

    fn parse_scanner_state(&mut self) -> Result<ScannerStateDef, ParseError> {
        // Current token is %scanner
        self.advance();
        let name = self.expect_ident()?;
        self.expect_token(TokenKind::LBrace)?;
        let mut directives = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at_eof() {
            match self.try_parse_scanner_directive()? {
                Some(dir) => directives.push(dir),
                None => {
                    return Err(self.error(format!(
                        "unexpected token in scanner state: {}",
                        self.peek().kind.describe()
                    )));
                }
            }
        }
        self.expect_token(TokenKind::RBrace)?;
        Ok(ScannerStateDef { name, directives })
    }

    // ------------------------------------------------------------------
    // Productions
    // ------------------------------------------------------------------

    fn parse_productions(&mut self, grammar: &mut Grammar) -> Result<(), ParseError> {
        while !self.at_eof() {
            // Skip scanner state definitions that appear between productions
            if matches!(self.peek().kind, TokenKind::Directive("%scanner")) {
                grammar.scanner_states.push(self.parse_scanner_state()?);
                continue;
            }
            grammar.productions.push(self.parse_production()?);
        }
        Ok(())
    }

    fn parse_production(&mut self) -> Result<Production, ParseError> {
        let lhs = self.expect_ident()?;
        self.expect_token(TokenKind::Colon)?;
        let mut alternatives = Vec::new();
        loop {
            alternatives.push(self.parse_alternation()?);
            if self.at(TokenKind::Pipe) {
                self.advance();
            } else {
                break;
            }
        }
        self.expect_token(TokenKind::Semicolon)?;
        Ok(Production { lhs, alternatives })
    }

    fn parse_alternation(&mut self) -> Result<Alternation, ParseError> {
        let mut factors = Vec::new();
        loop {
            if self.at_end_of_alternation() {
                break;
            }
            factors.push(self.parse_factor()?);
        }
        Ok(factors)
    }

    /// True if the current token ends an alternation (i.e. cannot start a factor).
    fn at_end_of_alternation(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Pipe
                | TokenKind::Semicolon
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Eof
        )
    }

    fn parse_factor(&mut self) -> Result<Factor, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::LParen => {
                self.advance();
                let mut alts = Vec::new();
                loop {
                    alts.push(self.parse_alternation()?);
                    if self.at(TokenKind::Pipe) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_token(TokenKind::RParen)?;
                Ok(Factor::Group(alts))
            }
            TokenKind::LBracket => {
                self.advance();
                let mut alts = Vec::new();
                loop {
                    alts.push(self.parse_alternation()?);
                    if self.at(TokenKind::Pipe) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_token(TokenKind::RBracket)?;
                Ok(Factor::Optional(alts))
            }
            TokenKind::LBrace => {
                self.advance();
                let mut alts = Vec::new();
                loop {
                    alts.push(self.parse_alternation()?);
                    if self.at(TokenKind::Pipe) {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_token(TokenKind::RBrace)?;
                Ok(Factor::Repeat(alts))
            }
            TokenKind::Lt => self.parse_token_with_states(),
            _ => Ok(Factor::Symbol(self.parse_symbol()?)),
        }
    }

    fn parse_symbol(&mut self) -> Result<Symbol, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Str(_) | TokenKind::RawStr(_) | TokenKind::Regex(_) => {
                Ok(Symbol::Token(self.parse_token_expr()?))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                let control = self.try_parse_ast_control()?;
                Ok(Symbol::NonTerminal { name, control })
            }
            _ => Err(self.error(format!(
                "expected symbol, found {}",
                self.peek().kind.describe()
            ))),
        }
    }

    fn parse_token_with_states(&mut self) -> Result<Factor, ParseError> {
        self.expect_token(TokenKind::Lt)?;
        let states = self.parse_identifier_list()?;
        self.expect_token(TokenKind::Gt)?;
        // The grammar allows ^ after '>' but we accept optional carets
        if self.at(TokenKind::Caret) {
            self.advance();
        }
        let expr = self.parse_token_expr()?;
        Ok(Factor::Symbol(Symbol::TokenWithStates {
            states,
            expr: Box::new(expr),
        }))
    }

    fn parse_token_expr(&mut self) -> Result<TokenExpr, ParseError> {
        let literal = self.expect_literal()?;
        let lookahead = match self.peek().kind.clone() {
            TokenKind::PosLookahead => {
                self.advance();
                Some(Lookahead::Positive(self.expect_literal()?))
            }
            TokenKind::NegLookahead => {
                self.advance();
                Some(Lookahead::Negative(self.expect_literal()?))
            }
            _ => None,
        };
        let control = self.try_parse_ast_control()?;
        Ok(TokenExpr {
            literal,
            lookahead,
            control,
        })
    }

    /// Parses AST control if present: `^`, `@name`, `: TypePath`, or
    /// `@name : TypePath`.
    fn try_parse_ast_control(&mut self) -> Result<Option<AstControl>, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Caret => {
                self.advance();
                Ok(Some(AstControl::Cut))
            }
            TokenKind::At => {
                self.advance();
                let member = self.expect_ident()?;
                if self.at(TokenKind::Colon) {
                    self.advance();
                    let ty = self.expect_type_path()?;
                    Ok(Some(AstControl::MemberWithUserType(member, ty)))
                } else {
                    Ok(Some(AstControl::MemberName(member)))
                }
            }
            TokenKind::Colon => {
                self.advance();
                let ty = self.expect_type_path()?;
                Ok(Some(AstControl::UserType(ty)))
            }
            _ => Ok(None),
        }
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn at(&self, kind: TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(&kind)
            && match (&self.peek().kind, kind) {
                (TokenKind::Ident(a), TokenKind::Ident(b)) => a == &b,
                _ => true,
            }
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn expect_token(&mut self, kind: TokenKind) -> Result<Token, ParseError> {
        if std::mem::discriminant(&self.peek().kind) != std::mem::discriminant(&kind) {
            return Err(self.error(format!(
                "expected {}, found {}",
                kind.describe(),
                self.peek().kind.describe()
            )));
        }
        Ok(self.advance())
    }

    fn expect_ident(&mut self) -> Result<String, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                Ok(name)
            }
            _ => Err(self.error(format!(
                "expected identifier, found {}",
                self.peek().kind.describe()
            ))),
        }
    }

    fn expect_string(&mut self) -> Result<String, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Str(s) => {
                let s = s.clone();
                self.advance();
                Ok(s)
            }
            _ => Err(self.error(format!(
                "expected string, found {}",
                self.peek().kind.describe()
            ))),
        }
    }

    /// Expects a literal (string, raw string, or regex).
    fn expect_literal(&mut self) -> Result<Literal, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Str(s) => {
                let lit = Literal::String(s.clone());
                self.advance();
                Ok(lit)
            }
            TokenKind::RawStr(s) => {
                let lit = Literal::Raw(s.clone());
                self.advance();
                Ok(lit)
            }
            TokenKind::Regex(s) => {
                let lit = Literal::Regex(s.clone());
                self.advance();
                Ok(lit)
            }
            _ => Err(self.error(format!(
                "expected literal, found {}",
                self.peek().kind.describe()
            ))),
        }
    }

    /// Expects a Rust qualified type path: `Ident (:: Ident)*`.
    fn expect_type_path(&mut self) -> Result<String, ParseError> {
        let mut path = self.expect_ident()?;
        while self.at(TokenKind::DoubleColon) {
            self.advance();
            path.push_str("::");
            path.push_str(&self.expect_ident()?);
        }
        Ok(path)
    }

    fn parse_identifier_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut list = vec![self.expect_ident()?];
        while self.at(TokenKind::Comma) {
            self.advance();
            list.push(self.expect_ident()?);
        }
        Ok(list)
    }

    fn expect_percent_percent(&mut self) -> Result<(), ParseError> {
        if !self.at(TokenKind::PercentPercent) {
            return Err(self.error(format!(
                "expected '%%%', found {}",
                self.peek().kind.describe()
            )));
        }
        self.advance();
        Ok(())
    }

    fn error(&self, message: String) -> ParseError {
        ParseError {
            offset: self.peek().start,
            message,
        }
    }
}
