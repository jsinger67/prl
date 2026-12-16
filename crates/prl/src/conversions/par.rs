//! PAR-format rendering of a grammar.
//!
//! Parol parity: `parol::conversions::par::render_par_string`. The renderer
//! outputs the *transformed* grammar (EBNF flattened into auxiliary
//! productions), decorated with index comments and provenance comments such
//! as `/* Vec<T>::Push */` / `/* Option */`. It is therefore a normalizer for
//! inspection and diffing rather than a source-faithful formatter — exactly
//! parol's behavior. Prolog metadata that lives outside the [`Cfg`] (title,
//! comment, grammar type) is taken from the syntax-level [`Grammar`].

use std::fmt::Write as _;

use crate::grammar::{
    Cfg, LookaheadExpr, ProdAttribute, RefAttribute, StateSwitchAction, Symbol, SymbolAttribute,
    TerminalKind, TerminalRole, BLOCK_COMMENT, LINE_COMMENT,
};
use crate::par_parser::ast::Grammar;

/// The delimiter that wraps a terminal pattern of the given kind.
fn delimiter(kind: TerminalKind) -> &'static str {
    match kind {
        TerminalKind::Legacy => "\"",
        TerminalKind::Raw => "'",
        TerminalKind::Regex => "/",
    }
}

/// Renders a transformed grammar in PAR format.
///
/// `add_index_comment` decorates each production with `/* i */`. The layout
/// follows parol: `%start`, prolog metadata, the initial scanner state's
/// directives (unwrapped), further states as `%scanner` blocks preceded by the
/// user-type declarations, then `%%` and the productions.
pub fn render_par_string(cfg: &Cfg, grammar: &Grammar, add_index_comment: bool) -> String {
    let mut out = String::new();

    out.push_str(&format!(
        "%start {}\n",
        cfg.nonterminals[cfg.start as usize].name
    ));
    if let Some(title) = &grammar.title {
        let _ = writeln!(out, "%title \"{title}\"");
    }
    if let Some(comment) = &grammar.comment {
        let _ = writeln!(out, "%comment \"{comment}\"");
    }
    // Parol only emits the grammar type for LALR(1); LL(k) is the default.
    let grammar_type = grammar
        .grammar_type
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    if grammar_type.as_deref() == Some("lalr(1)") {
        out.push_str("%grammar_type 'lalr(1)'\n");
    }

    // The initial scanner state's directives are rendered unwrapped, right
    // after the prolog metadata.
    render_state_directives(&mut out, cfg, 0);

    // User types.
    let mut user_types = String::new();
    for (name, path) in &cfg.user_types {
        let _ = writeln!(user_types, "%user_type {name} = {path}");
    }
    for (name, path) in &cfg.nt_types {
        let _ = writeln!(user_types, "%nt_type {name} = {path}");
    }
    if let Some(t) = &cfg.t_type {
        let _ = writeln!(user_types, "%t_type {t}");
    }

    // Further scanner states as `%scanner Name { ... }` blocks.
    let mut scanner_states = String::new();
    for idx in 1..cfg.scanner_states.len() {
        let mut directives = String::new();
        render_state_directives(&mut directives, cfg, idx);
        if !directives.is_empty() {
            // parol puts the block contents on their own lines.
            directives.insert(0, '\n');
            let _ = writeln!(
                scanner_states,
                "%scanner {} {{\n{}}}",
                cfg.scanner_states[idx].name,
                directives.trim_end_matches('\n')
            );
            scanner_states.push('\n');
        }
    }

    let width = cfg.productions.len().to_string().len();
    let mut productions = String::new();
    for (i, p) in cfg.productions.iter().enumerate() {
        if add_index_comment {
            let _ = write!(productions, "/* {i:width$} */ ");
        }
        productions.push_str(&render_production(cfg, p));
        productions.push('\n');
    }

    let _ = write!(out, "{user_types}\n{scanner_states}%%\n\n{productions}");
    out
}

/// Renders the directives of one scanner state. Comment terminals are filled
/// in from the reserved terminal slots (the transform stores directive
/// literals there), as parol renders them from its `ScannerConfig`.
fn render_state_directives(out: &mut String, cfg: &Cfg, state_idx: usize) {
    let state = &cfg.scanner_states[state_idx];
    let indent = if state_idx == 0 { "" } else { "    " };

    // Comment terminals: the reserved slots carry the directive literals.
    let line_comment = &cfg.terminals[LINE_COMMENT as usize];
    if !line_comment.patterns.is_empty() {
        let _ = writeln!(
            out,
            "{indent}%line_comment \"{}\"",
            line_comment.patterns[0]
        );
    }
    let block_comment = &cfg.terminals[BLOCK_COMMENT as usize];
    if block_comment.patterns.len() == 2 {
        let _ = writeln!(
            out,
            "{indent}%block_comment \"{}\" \"{}\"",
            block_comment.patterns[0], block_comment.patterns[1]
        );
    }

    if state.auto_newline_off {
        let _ = writeln!(out, "{indent}%auto_newline_off");
    }
    if state.auto_ws_off {
        let _ = writeln!(out, "{indent}%auto_ws_off");
    }

    if !state.skip.is_empty() {
        let mut skipped: Vec<String> = state
            .skip
            .iter()
            .map(|&t| terminal_name_or_index(cfg, t as usize))
            .collect();
        skipped.sort();
        skipped.dedup();
        if !skipped.is_empty() {
            let _ = writeln!(out, "{indent}%skip {}", skipped.join(", "));
        }
    }

    // State transitions, grouped per target and sorted for deterministic
    // output (as parol does).
    let mut groups: Vec<(String, Vec<String>)> = Vec::new(); // (action line, triggers)
    for tr in &state.transitions {
        let action = match &tr.action {
            StateSwitchAction::Enter(name) => format!("%enter {name}"),
            StateSwitchAction::Push(name) => format!("%push {name}"),
            StateSwitchAction::Pop => "%pop".to_owned(),
        };
        let trigger = terminal_name_or_index(cfg, tr.trigger as usize);
        match groups.iter().position(|(a, _)| *a == action) {
            Some(pos) => groups[pos].1.push(trigger),
            None => groups.push((action, vec![trigger])),
        }
    }
    groups.sort();
    for (action, triggers) in groups {
        let _ = writeln!(out, "{indent}%on {} {action}", triggers.join(", "));
    }

    if state_idx == 0 && cfg.allow_unmatched {
        let _ = writeln!(out, "%allow_unmatched");
    }
}

/// A terminal's name for directive lists (`%skip`, `%on`); falls back to the
/// numeric index like parol does for unnamed terminals.
fn terminal_name_or_index(cfg: &Cfg, t: usize) -> String {
    let term = &cfg.terminals[t];
    if term.name.is_empty() {
        format!("{t}")
    } else {
        term.name.clone()
    }
}

/// Renders one production: `Name /* Vec<T>::Push */: rhs;`.
pub fn render_production(cfg: &Cfg, p: &crate::grammar::Production) -> String {
    let name = cfg.nonterminals[p.lhs as usize].name.clone();
    let lhs = match &p.attribute {
        None => name,
        Some(attr) => format!("{name} /* {} */", attribute_label(attr)),
    };

    let mut rhs = String::new();
    for (i, symbol) in p.rhs.iter().enumerate() {
        if i > 0 {
            rhs.push(' ');
        }
        let _ = write!(rhs, "{}", render_symbol(cfg, symbol, &p.attributes[i]));
    }

    format!("{lhs}: {rhs};")
}

/// The comment text for a production attribute (parol's `ProductionAttribute`
/// display strings).
fn attribute_label(attr: &ProdAttribute) -> &'static str {
    match attr {
        ProdAttribute::VecPush => "Vec<T>::Push",
        ProdAttribute::VecNew => "Vec<T>::New",
        ProdAttribute::OptionSome => "Option<T>::Some",
        ProdAttribute::OptionNone => "Option<T>::None",
    }
}

/// Renders one RHS symbol with its attributes (parol's `Symbol` display,
/// including scanner-state restrictions and lookahead conditions).
fn render_symbol(cfg: &Cfg, symbol: &Symbol, attr: &SymbolAttribute) -> String {
    match *symbol {
        Symbol::Terminal(idx) => render_terminal(cfg, idx as usize, attr),
        Symbol::NonTerminal(nt) => {
            let name = cfg.nonterminals[nt as usize].name.clone();
            let mut s = decorate_base(&name, attr);
            if let Some(m) = &attr.member_name {
                let _ = write!(s, "@{m}");
            }
            if let Some(u) = &attr.user_type {
                let _ = write!(s, " : {u}");
            }
            s
        }
        Symbol::Epsilon => "\u{03B5}".to_owned(), // lowercase epsilon, as parol
    }
}

/// The base rendering of a symbol before member/user-type suffixes, carrying
/// the cut and reference-attribute decorations.
fn decorate_base(base: &str, attr: &SymbolAttribute) -> String {
    let mut s = if attr.cut {
        format!("{base}^ /* Clipped */")
    } else {
        base.to_owned()
    };
    match attr.ref_attribute {
        Some(RefAttribute::Vec) => s.push_str(" /* Vec */"),
        Some(RefAttribute::Option) => s.push_str(" /* Option */"),
        None => {}
    }
    s
}

fn render_terminal(cfg: &Cfg, idx: usize, attr: &SymbolAttribute) -> String {
    let term = &cfg.terminals[idx];
    // The end-of-input terminal never appears in user productions; guard anyway.
    if term.role == TerminalRole::Eoi {
        return "$".to_owned();
    }

    let pattern = if term.patterns.is_empty() {
        term.name.clone()
    } else {
        format!(
            "{}{}{}",
            delimiter(term.kind),
            term.patterns[0],
            delimiter(term.kind)
        )
    };
    let mut s = decorate_base(&pattern, attr);

    if let Some(la) = &attr.lookahead {
        let _ = write!(s, " {}", render_lookahead(la));
    }
    if let Some(m) = &attr.member_name {
        let _ = write!(s, "@{m}");
    }
    if let Some(u) = &attr.user_type {
        let _ = write!(s, " : {u}");
    }

    // Scanner-state restriction: omitted when the terminal is global or
    // confined to the initial state (parol's `vec![0]` convention).
    if !term.states.is_empty() && term.states != vec![0] {
        let names: Vec<String> = term
            .states
            .iter()
            .map(|&s| cfg.scanner_states[s].name.clone())
            .collect();
        return format!("<{}>{s}", names.join(", "));
    }
    s
}

fn render_lookahead(la: &LookaheadExpr) -> String {
    format!(
        "{}{}{}{}",
        if la.positive { "?=" } else { "?!" },
        delimiter(la.kind),
        la.pattern,
        delimiter(la.kind)
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::obtain_cfg;

    #[test]
    fn render_calc_printed() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/calc/calc.par"
        ));
        let (cfg, grammar) = obtain_cfg(path).expect("calc.par should load");
        let rendered = render_par_string(&cfg, &grammar, true);
        if std::env::var("PRL_PRINT").is_ok() {
            println!("{rendered}");
        }
        assert!(rendered.starts_with("%start Calc\n"));
    }

    /// The rendered grammar must re-parse and rebuild into a Cfg with the
    /// same production structure. (Annotation comments like `/* Vec */` are
    /// stripped by the lexer on re-parsing, so byte-identical idempotence is
    /// not expected — matching parol's behavior for transformed grammars.)
    #[test]
    fn render_round_trips() {
        for example in ["calc", "json"] {
            let path_str = format!(
                "{}/../../examples/{example}/{example}.par",
                env!("CARGO_MANIFEST_DIR")
            );
            let path = std::path::Path::new(&path_str);
            let (cfg, grammar) = obtain_cfg(path).expect("example should load");
            let rendered = render_par_string(&cfg, &grammar, false);
            let grammar2 = crate::par_parser::parse_grammar(&rendered)
                .expect("rendered grammar should re-parse");
            let cfg2 = crate::grammar::transform::build_cfg(&grammar2)
                .expect("rendered grammar should build");
            assert_eq!(
                cfg.productions.len(),
                cfg2.productions.len(),
                "production count changed for {example}"
            );
        }
    }
}
