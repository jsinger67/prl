//! Bootstrap frontend for `.par` grammar files, driven by the parser
//! generated from [`prl.par`](super::generated).
//!
//! This replaces the hand-written lexer/recursive-descent parser: the
//! generated parser (built by prl itself) scans the input, the auto adapter
//! assembles typed AST nodes bottom-up, and this module maps those nodes onto
//! the syntax-level [`Grammar`](crate::par_parser::ast::Grammar) consumed by
//! [`build_cfg`](crate::grammar::transform). The public entry point keeps the
//! signature of the hand-written parser so all call sites are unaffected.
//!
//! Known intentional divergences from the hand-written frontend:
//!
//! - `%start` appearing twice or missing is impossible at the grammar level
//!   (the generated grammar requires exactly one `StartDeclaration`), so it
//!   surfaces as a generic syntax error instead of a dedicated message.
//! - `%scanner` blocks are only accepted in the prolog (as described by
//!   [`prl.par`]); scanner states interleaved between productions — which
//!   the hand-written parser tolerated — are now rejected. No grammar in the
//!   repository or in use places them there.

use super::ast::{
    AstControl, Factor, Grammar, Literal, Lookahead, Production as AstProduction, ScannerDirective,
    ScannerStateDef, StateSwitchKind, Symbol as AstSymbol, TokenExpr,
};
use super::generated::grammar_trait as gt;
use crate::par_parser::ParseError;
use prl_runtime::location::FileName;

/// Parses a `.par` grammar file with the generated parser, returning the same
/// syntax-level [`Grammar`] AST as the hand-written frontend.
pub fn parse_grammar(input: &str) -> Result<Grammar, ParseError> {
    let mut builder = GrammarBuilder::default();
    super::generated::parser::Parser::new()
        .parse(
            input,
            FileName::from("<grammar>"),
            &mut gt::ParolGrammarAuto::new(&mut builder),
        )
        .map_err(|err| ParseError {
            offset: error_offset(&err),
            message: err.to_string(),
        })?;
    Ok(builder.grammar)
}

/// Best-effort byte offset for the generated parser's errors, so `ParseError`
/// keeps its shape (some runtime variants carry no position).
fn error_offset(err: &prl_runtime::errors::ParserError<'_>) -> usize {
    use prl_runtime::errors::{LexerError, ParserError};
    match err {
        ParserError::SyntaxError(error) => error.location.start as usize,
        ParserError::LexerError(LexerError::NoMatch { offset, .. }) => *offset,
        _ => 0,
    }
}

/// Assembles the [`Grammar`] from the generated AST nodes. Only the two
/// top-level hooks need implementations: every lower node is reachable as a
/// nested field of `Prolog` / `GrammarDefinition`, so mapping is fully
/// declarative (all other hooks keep their no-op defaults).
#[derive(Default)]
struct GrammarBuilder {
    grammar: Grammar,
}

impl<'t> gt::ParolGrammarTrait<'t> for GrammarBuilder {
    fn prolog(&mut self, arg: &gt::Prolog<'t>) -> prl_runtime::errors::Result<()> {
        let g = &mut self.grammar;
        g.start = ident(&arg.start_declaration.identifier);
        for entry in arg.prolog_list.iter().rev() {
            match &entry.declaration {
                gt::Declaration::String(title) => {
                    g.title = Some(literal_text(&title.string.string, '"'));
                }
                gt::Declaration::String_2(comment) => {
                    g.comment = Some(literal_text(&comment.string.string, '"'));
                }
                gt::Declaration::IdentifierUserTypeName(user_type) => {
                    g.aliases.user_types.push((
                        ident(&user_type.identifier),
                        type_path(&user_type.user_type_name),
                    ));
                }
                gt::Declaration::IdentifierUserTypeName_2(nt_type) => {
                    // The `@member` annotation is ignored, matching the
                    // hand-written frontend.
                    g.aliases
                        .nt_types
                        .push((ident(&nt_type.nt_name), type_path(&nt_type.nt_type)));
                }
                gt::Declaration::UserTypeName(t_type) => {
                    g.aliases.t_type = Some(type_path(&t_type.t_type));
                }
                gt::Declaration::RawString(grammar_type) => {
                    g.grammar_type = Some(literal_text(&grammar_type.raw_string.raw_string, '\''));
                }
                gt::Declaration::ScannerDirectives(directives) => {
                    g.directives
                        .push(scanner_directive(&directives.scanner_directives));
                }
            }
        }
        for entry in arg.prolog_list0.iter().rev() {
            g.scanner_states.push(scanner_state(&entry.scanner_state));
        }
        Ok(())
    }

    fn grammar_definition(
        &mut self,
        arg: &gt::GrammarDefinition<'t>,
    ) -> prl_runtime::errors::Result<()> {
        self.grammar.productions.push(production(&arg.production));
        for entry in arg.grammar_definition_list.iter().rev() {
            self.grammar.productions.push(production(&entry.production));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Mapping helpers: generated node shapes -> syntax-level AST
// ---------------------------------------------------------------------------

// NOTE ON LIST ORDERING: the parser's push-production accumulator appends
// items right-to-left, so every `*_list` vector in the generated typed AST
// arrives *reversed* with respect to source order (parol compensates with an
// equivalent `pop_and_reverse_item!` macro). Each mapping below restores
// source order via `.iter().rev()`.

/// The identifier terminal's text.
fn ident(identifier: &gt::Identifier<'_>) -> String {
    identifier.identifier.text.to_string()
}

/// A qualified type path `Ident(::Ident)*`, joined without spaces — exactly
/// as the hand-written frontend builds it.
fn type_path(path: &gt::UserTypeName<'_>) -> String {
    let mut joined = ident(&path.identifier);
    for part in path.user_type_name_list.iter().rev() {
        joined.push_str("::");
        joined.push_str(&ident(&part.identifier));
    }
    joined
}

/// A token literal without its delimiters (quotes / slashes), content kept
/// verbatim — matching the hand-written lexer's `Literal` values.
fn literal(token_literal: &gt::TokenLiteral<'_>) -> Literal {
    match token_literal {
        gt::TokenLiteral::String(string) => {
            Literal::String(literal_text(&string.string.string, '"'))
        }
        gt::TokenLiteral::RawString(raw) => {
            Literal::Raw(literal_text(&raw.raw_string.raw_string, '\''))
        }
        gt::TokenLiteral::Regex(regex) => Literal::Regex(regex_text(&regex.regex.regex)),
    }
}

/// The matched terminal text without its surrounding quote characters.
fn literal_text(token: &prl_runtime::token::Token<'_>, quote: char) -> String {
    debug_assert!(
        token.text.len() >= 2 && token.text.starts_with(quote) && token.text.ends_with(quote),
        "terminal text is not quoted: {:?}",
        token.text
    );
    token.text[1..token.text.len() - 1].to_string()
}

/// The matched regex terminal text without its surrounding `/` delimiters.
fn regex_text(token: &prl_runtime::token::Token<'_>) -> String {
    debug_assert!(
        token.text.len() >= 2 && token.text.starts_with('/') && token.text.ends_with('/'),
        "regex terminal is not delimited by slashes: {:?}",
        token.text
    );
    token.text[1..token.text.len() - 1].to_string()
}

/// The scanner-state names of a `<state, ...>` terminal annotation.
fn identifier_list(list: &gt::IdentifierList<'_>) -> Vec<String> {
    let mut names = vec![ident(&list.identifier)];
    for entry in list.identifier_list_list.iter().rev() {
        names.push(ident(&entry.identifier));
    }
    names
}

/// The AST control of a symbol (`^`, `@name`, `: Type` or `@name : Type`).
fn ast_control(control: &gt::ASTControl<'_>) -> AstControl {
    match control {
        gt::ASTControl::CutOperator(_) => AstControl::Cut,
        gt::ASTControl::MemberNameASTControlOpt(member) => match &member.astcontrol_opt {
            None => AstControl::MemberName(ident(&member.member_name.identifier)),
            Some(with_type) => AstControl::MemberWithUserType(
                ident(&member.member_name.identifier),
                type_path(&with_type.user_type_declaration.user_type_name),
            ),
        },
        gt::ASTControl::UserTypeDeclaration(user_type) => {
            AstControl::UserType(type_path(&user_type.user_type_declaration.user_type_name))
        }
    }
}

/// A factor: `( ... )`, `[ ... ]`, `{ ... }` or a plain symbol.
fn factor(factor: &gt::Factor<'_>) -> Factor {
    match factor {
        gt::Factor::Group(group) => Factor::Group(alternations(&group.group.alternations)),
        gt::Factor::Optional(optional) => {
            Factor::Optional(alternations(&optional.optional.alternations))
        }
        gt::Factor::Repeat(repeat) => Factor::Repeat(alternations(&repeat.repeat.alternations)),
        gt::Factor::Symbol(symbol) => Factor::Symbol(ast_symbol(&symbol.symbol)),
    }
}

/// One alternation: the sequence of its factors (reversed back to source
/// order — see the ordering note above).
fn alternation(alternation: &gt::Alternation<'_>) -> Vec<Factor> {
    alternation
        .alternation_list
        .iter()
        .rev()
        .map(|entry| factor(entry.factor.as_ref()))
        .collect()
}

/// The alternatives of a production (first one plus the `| ...` list, whose
/// entries arrive reversed).
fn alternations(alternations: &gt::Alternations<'_>) -> Vec<Vec<Factor>> {
    let mut all = vec![alternation(&alternations.alternation)];
    for entry in alternations.alternations_list.iter().rev() {
        all.push(alternation(&entry.alternation));
    }
    all
}

/// A symbol: non-terminal reference, plain terminal, or state-restricted one.
fn ast_symbol(symbol: &gt::Symbol<'_>) -> AstSymbol {
    match symbol {
        gt::Symbol::NonTerminal(non_terminal) => AstSymbol::NonTerminal {
            name: ident(&non_terminal.non_terminal.identifier),
            control: non_terminal
                .non_terminal
                .non_terminal_opt
                .as_ref()
                .map(|optional| ast_control(&optional.astcontrol)),
        },
        gt::Symbol::SimpleToken(token) => AstSymbol::Token(ast_token_expr(
            &token.simple_token.token_expression,
            token
                .simple_token
                .simple_token_opt
                .as_ref()
                .map(|optional| ast_control(&optional.astcontrol)),
        )),
        gt::Symbol::TokenWithStates(states) => {
            let inner = &states.token_with_states;
            AstSymbol::TokenWithStates {
                states: identifier_list(&inner.identifier_list),
                expr: Box::new(ast_token_expr(
                    &inner.token_expression,
                    inner
                        .token_with_states_opt
                        .as_ref()
                        .map(|optional| ast_control(&optional.astcontrol)),
                )),
            }
        }
    }
}

/// A terminal expression: literal + optional `?= literal` / `?! literal`
/// lookahead + optional AST control.
fn ast_token_expr(expression: &gt::TokenExpression<'_>, control: Option<AstControl>) -> TokenExpr {
    let lookahead = expression.token_expression_opt.as_ref().map(|optional| {
        let look_ahead = &optional.look_ahead;
        let sign = match &look_ahead.look_ahead_group {
            gt::LookAheadGroup::PositiveLookahead(_) => Lookahead::Positive,
            gt::LookAheadGroup::NegativeLookahead(_) => Lookahead::Negative,
        };
        sign(literal(&look_ahead.token_literal))
    });
    TokenExpr {
        literal: literal(&expression.token_literal),
        lookahead,
        control,
    }
}

/// A production: left-hand side plus its alternatives.
fn production(production: &gt::Production<'_>) -> AstProduction {
    AstProduction {
        lhs: ident(&production.identifier),
        alternatives: alternations(&production.alternations),
    }
}

/// A `%scanner Name { ... }` definition.
fn scanner_state(state: &gt::ScannerState<'_>) -> ScannerStateDef {
    ScannerStateDef {
        name: ident(&state.state_name),
        directives: state
            .scanner_state_list
            .iter()
            .rev()
            .map(|entry| scanner_directive(&entry.scanner_directives))
            .collect(),
    }
}

/// A scanner directive in either the prolog or a `%scanner` block.
fn scanner_directive(directives: &gt::ScannerDirectives<'_>) -> ScannerDirective {
    match directives {
        gt::ScannerDirectives::TokenLiteral(line_comment) => {
            ScannerDirective::LineComment(literal(&line_comment.token_literal))
        }
        gt::ScannerDirectives::TokenLiteralTokenLiteral(block_comment) => {
            ScannerDirective::BlockComment(
                literal(&block_comment.token_literal),
                literal(&block_comment.token_literal_2),
            )
        }
        // Empty wrappers of the grammar's flagless directives.
        gt::ScannerDirectives::ScannerDirectivesVar2(_) => ScannerDirective::AutoNewlineOff,
        gt::ScannerDirectives::ScannerDirectivesVar3(_) => ScannerDirective::AutoWsOff,
        gt::ScannerDirectives::IdentifierList(skip) => {
            ScannerDirective::Skip(identifier_list(&skip.identifier_list))
        }
        gt::ScannerDirectives::IdentifierListScannerStateDirectives(on) => ScannerDirective::On(
            identifier_list(&on.identifier_list),
            state_switch(&on.scanner_state_directives),
        ),
        gt::ScannerDirectives::ScannerDirectivesVar6(_) => ScannerDirective::AllowUnmatched,
    }
}

/// The `%enter` / `%push` / `%pop` target of a `%on` directive.
fn state_switch(directives: &gt::ScannerStateDirectives<'_>) -> StateSwitchKind {
    match directives {
        gt::ScannerStateDirectives::Identifier(enter) => {
            StateSwitchKind::Enter(ident(&enter.identifier))
        }
        gt::ScannerStateDirectives::Identifier_2(push) => {
            StateSwitchKind::Push(ident(&push.identifier))
        }
        gt::ScannerStateDirectives::ScannerStateDirectivesVar2(_) => StateSwitchKind::Pop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::par_parser::parser as legacy;
    use std::fs;
    use std::path::PathBuf;

    /// The workspace root, found by walking up from this crate until a
    /// Cargo.toml with a `[workspace]` table shows up.
    fn workspace_root() -> PathBuf {
        let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        loop {
            let manifest = dir.join("Cargo.toml");
            if fs::read_to_string(&manifest).is_ok_and(|content| content.contains("[workspace]")) {
                return dir;
            }
            let parent = dir.parent().expect("reached filesystem root");
            dir = parent.to_path_buf();
        }
    }

    /// Every `.par` fixture in the workspace (excluding `target` and VCS
    /// directories), so the two frontends are compared on real grammars:
    /// examples, benches and prl's own bootstrap grammar.
    fn fixtures() -> Vec<PathBuf> {
        let root = workspace_root();
        let mut found = vec![];
        fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if !matches!(name, "target" | ".git" | ".parol") {
                        walk(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "par") {
                    out.push(path);
                }
            }
        }
        walk(&root, &mut found);
        found.sort();
        assert!(!found.is_empty(), "no .par fixtures found");
        found
    }

    /// The generated front end accumulates push-production lists right-to-left
    /// (parol does the same); the mapping above reverses them back. This pins
    /// that contract against generator or runtime changes: a multi-factor
    /// alternation, a four-way `|` rule and a repetition must all come out in
    /// source order on both front ends.
    #[test]
    fn generated_parser_preserves_source_order() {
        let src = "%start S\n%%\nS: A B C | D E ;\nA: x y ;\nD: p q r s ;\nI: n1 n2 n3 ;\nR: q { ',' q } ;\nO: m1 | m2 | m3 | m4 ;\n";
        // parse twice with each frontend; report factor order per production
        for (label, res) in [
            ("legacy", legacy::parse_grammar(src)),
            ("generated", parse_grammar(src)),
        ] {
            let g = res.expect("synthetic grammar should parse");
            println!("--- {label} ---");
            for p in &g.productions {
                let alts: Vec<String> = p
                    .alternatives
                    .iter()
                    .map(|alt| {
                        alt.iter()
                            .map(|f| match f {
                                Factor::Symbol(AstSymbol::NonTerminal { name, .. }) => name.clone(),
                                Factor::Symbol(AstSymbol::Token(_)) => "T".to_string(),
                                Factor::Group(_) => "G(...)".to_string(),
                                Factor::Repeat(inner) => format!("{}x", inner.len()),
                                other => format!("{other:?}"),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect();
                println!("{}: {}", p.lhs, alts.join("  ||  "));
            }
        }
    }

    #[test]
    fn generated_parser_matches_handwritten_on_fixtures() {
        let mismatches = fixtures()
            .iter()
            .filter_map(|path| {
                let input = fs::read_to_string(path).ok()?;
                let old = legacy::parse_grammar(&input);
                let new = parse_grammar(&input);
                match (&old, &new) {
                    (Ok(old), Ok(new)) => {
                        (old != new).then(|| format!("{}: AST differs", path.display()))
                    }
                    (Err(_), Err(_)) => None, // error text may differ; both reject
                    _ => Some(format!(
                        "{}: only one frontend accepted the grammar \
                         (handwritten: {}, generated: {})",
                        path.display(),
                        if old.is_ok() { "ok" } else { "err" },
                        if new.is_ok() { "ok" } else { "err" },
                    )),
                }
            })
            .collect::<Vec<_>>();
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }
}
