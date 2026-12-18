//! Scanner compilation for a whole grammar.
//!
//! [`compile_scanner`] turns a [`Cfg`] into the baked tables the renderer
//! emits as static data: one DFA per scanner state (built from the terminals
//! valid in that state), the terminal-triggered state switches, and the
//! per-state skip lists. Character classes are global (one shared
//! partition) so all DFAs use the same class ids.
//!
//! Special cases:
//!
//! - The auto WHITESPACE terminal matches Unicode whitespace except
//!   newline and carriage return (its stored pattern is scnr2 syntax, which
//!   the DFA lexer must not parse).
//! - Block comments are compiled from their start *and* end pattern: after
//!   the start pattern, an injected string-search automaton ("restart"
//!   determinization) scans the comment body for the first occurrence of
//!   the end pattern.
//! - `Raw` literals (`'...'`) have their regex meta characters escaped
//!   before compilation.
//! - After compilation, every user terminal must be reachable in at least
//!   one DFA's accept states: scanning is longest-match with lowest-index
//!   tie-breaking, so a terminal fully shadowed by an overlapping pattern
//!   can never be emitted and its grammar would silently never parse.

use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use super::classes::{collect_base_sets, ClassSet};
use super::nfa_dfa::{
    determinize, determinize_with_restart, minimize, CompiledDfa, Label, Nfa, NOT_ACCEPTING,
};
use super::pattern::{compile_pattern, RegexAst};
use crate::grammar::{Cfg, Terminal, TerminalIndex, TerminalKind, TerminalRole};

/// A compiled scanner state switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledSwitchAction {
    /// `%enter state` — the new state is pushed onto the stack implicitly.
    Enter(usize),
    /// `%push state` — the new state is pushed on top of the current one.
    Push(usize),
    /// `%pop` — the current scanner state is popped from the stack.
    Pop,
}

/// A terminal-triggered switch of one scanner state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledSwitch {
    /// The terminal that triggers the switch.
    pub trigger: TerminalIndex,
    /// What to do when the terminal is seen.
    pub action: CompiledSwitchAction,
}

/// The compiled scanner: everything the renderer bakes into generated code.
#[derive(Debug)]
pub struct CompiledScanner {
    /// One DFA per scanner state (index = scanner state index).
    pub dfas: Vec<CompiledDfa>,
    /// Per scanner state: terminal-triggered switches.
    pub switches: Vec<Vec<CompiledSwitch>>,
    /// Per scanner state: tokens skipped in that state.
    pub skip_tokens_by_state: Vec<Vec<TerminalIndex>>,
    /// The character classes shared by all DFAs (for the classify function).
    pub class_set: ClassSet,
}

/// Escapes regex meta characters so a literal (`'...'`) pattern matches its
/// text verbatim.
fn escape_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if r"\.+*?()[]{}|^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The Unicode whitespace character set used by the auto WHITESPACE
/// terminal, excluding newline and carriage return. (The stored pattern is
/// scnr2 syntax; the DFA lexer matches the character set directly.)
fn unicode_whitespace_ranges() -> Vec<(char, char)> {
    let cp = |v: u32| char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER);
    vec![
        (cp(0x09), cp(0x09)), // tab
        (cp(0x0B), cp(0x0C)), // vertical tab, form feed
        (' ', ' '),
        (cp(0x85), cp(0x85)), // next line
        (cp(0xA0), cp(0xA0)), // no-break space
        (cp(0x1680), cp(0x1680)),
        (cp(0x2000), cp(0x200A)),
        (cp(0x202F), cp(0x202F)),
        (cp(0x205F), cp(0x205F)),
        (cp(0x3000), cp(0x3000)),
    ]
}

/// Whether terminal `t_idx` participates in the DFA of scanner state
/// `state_idx`.
fn terminal_included(cfg: &Cfg, t_idx: TerminalIndex, state_idx: usize) -> bool {
    let terminal = &cfg.terminals[t_idx as usize];
    match terminal.role {
        // The end-of-input marker has no pattern.
        TerminalRole::Eoi => false,
        TerminalRole::NewLine => {
            !terminal.patterns.is_empty() && !cfg.scanner_states[state_idx].auto_newline_off
        }
        TerminalRole::Whitespace => {
            !terminal.patterns.is_empty() && !cfg.scanner_states[state_idx].auto_ws_off
        }
        TerminalRole::LineComment | TerminalRole::BlockComment => {
            // Comment patterns are set per scanner state by the directives.
            !terminal.patterns.is_empty()
        }
        TerminalRole::User => terminal.states.is_empty() || terminal.states.contains(&state_idx),
    }
}

/// The regex pattern source of a terminal for compilation: `Raw` literals
/// are escaped, all other kinds are used verbatim. Line comments follow
/// parol's semantics and extend to the end of the line (including the
/// newline itself).
fn terminal_patterns(terminal: &Terminal) -> Vec<String> {
    let patterns: Vec<String> = match terminal.kind {
        TerminalKind::Raw => terminal
            .patterns
            .iter()
            .map(|p| escape_literal(p))
            .collect(),
        _ => terminal.patterns.clone(),
    };
    if terminal.role == TerminalRole::LineComment && !patterns.is_empty() {
        return patterns
            .iter()
            .map(|p| format!("{p}.*(\\r\\n|\\r|\\n)?"))
            .collect();
    }
    patterns
}

/// Compiles one scanner state into a minimized DFA.
fn compile_state_dfa(cfg: &Cfg, state_idx: usize, class_set: &ClassSet) -> Result<CompiledDfa> {
    let mut nfa = Nfa::default();
    let global_start = nfa.new_state(); // always 0

    for t_idx in 0..cfg.terminals.len() as TerminalIndex {
        if !terminal_included(cfg, t_idx, state_idx) {
            continue;
        }
        let terminal = &cfg.terminals[t_idx as usize];
        let patterns = terminal_patterns(terminal);

        match terminal.role {
            // The auto whitespace terminal: Unicode whitespace minus the
            // newline and carriage return.
            TerminalRole::Whitespace => {
                let ast = RegexAst::CharSet(unicode_whitespace_ranges());
                let (s, e) = nfa.build_fragment(&ast, class_set)?;
                nfa.add_edge(global_start, Label::Epsilon, s);
                nfa.finals[e as usize] = Some(t_idx);
            }
            // Block comments compile from start and end pattern; a grammar
            // may declare several styles (e.g. Pascal's `(* *)` and `{ }`),
            // each compiled as its own automaton injecting into this state.
            TerminalRole::BlockComment
                if patterns.len() >= 2 && patterns.len().is_multiple_of(2) =>
            {
                for pair in patterns.chunks(2) {
                    let s_start =
                        build_block_comment(&mut nfa, &pair[0], &pair[1], t_idx, class_set)?;
                    nfa.add_edge(global_start, Label::Epsilon, s_start);
                }
            }
            // Everything else: a single regex pattern.
            _ => {
                let ast = compile_pattern(&patterns[0])?;
                let (s, e) = nfa.build_fragment(&ast, class_set)?;
                nfa.add_edge(global_start, Label::Epsilon, s);
                nfa.finals[e as usize] = Some(t_idx);
            }
        }
    }

    let num_classes = class_set.num_classes();
    let raw = determinize(&nfa, num_classes);
    Ok(CompiledDfa::from_dfa(&minimize(&raw), num_classes))
}

/// Compiles a block comment terminal into the main automaton: the start
/// pattern followed by an injected string-search automaton that scans the
/// comment body for the first occurrence of the end pattern. Returns the
/// fragment's start state (the caller connects it to the global start).
fn build_block_comment(
    nfa: &mut Nfa,
    start_pattern: &str,
    end_pattern: &str,
    terminal: TerminalIndex,
    class_set: &ClassSet,
) -> Result<u32> {
    let (s_start, e_start) = nfa.build_fragment(&compile_pattern(start_pattern)?, class_set)?;

    // The end matcher: determinize with unconditional restart so that any
    // character is consumed without losing the running match, then minimize.
    let mut end_nfa = Nfa::default();
    let (e_s, e_e) = end_nfa.build_fragment(&compile_pattern(end_pattern)?, class_set)?;
    // A complete end pattern ends the comment.
    end_nfa.finals[e_e as usize] = Some(terminal);
    let dfa_end = minimize(&determinize_with_restart(
        &end_nfa,
        class_set.num_classes(),
        e_s,
    ));

    // Inject the comment-body automaton into the main NFA: one state per
    // DFA state, explicit class edges mirroring its move table. Accepting
    // states are absorbing — no outgoing character edges — so that
    // longest-match tokenization commits at the *first* end pattern instead
    // of greedily extending to a later one (two block comments in one input
    // would otherwise fuse into a single, ever-growing token).
    let cid: Vec<u32> = (0..dfa_end.moves.len()).map(|_| nfa.new_state()).collect();
    for (i, row) in dfa_end.moves.iter().enumerate() {
        if dfa_end.accepts[i].is_some() {
            continue;
        }
        for (c, target) in row.iter().copied().enumerate() {
            if let Some(t) = target {
                nfa.add_edge(cid[i], Label::Class(c as u32), cid[t]);
            }
        }
    }
    for (i, accepting) in dfa_end.accepts.iter().enumerate() {
        if accepting.is_some() {
            nfa.finals[cid[i] as usize] = Some(terminal);
        }
    }

    // After the start pattern, enter the comment body.
    nfa.add_edge(e_start, Label::Epsilon, cid[0]);
    Ok(s_start)
}

/// Verifies that every user terminal can actually be tokenized. Scanning is
/// longest-match with the lowest terminal index winning ties, so a terminal
/// whose language is fully shadowed by an overlapping pattern (e.g.
/// `/[0-9]/` next to `/[0-9]+/`) never produces a token — the grammar could
/// then never parse, and the failure would only surface at runtime as a
/// confusing lookahead error. Reject such terminals at generation time.
fn verify_terminals_reachable(scanner: &CompiledScanner, cfg: &Cfg) -> Result<()> {
    let mut accepted: BTreeSet<TerminalIndex> = BTreeSet::new();
    for dfa in &scanner.dfas {
        for &a in &dfa.accept {
            if a != NOT_ACCEPTING {
                accepted.insert(a as TerminalIndex);
            }
        }
    }

    for (idx, terminal) in cfg.terminals.iter().enumerate() {
        if terminal.role != TerminalRole::User || terminal.patterns.is_empty() {
            continue;
        }
        if !accepted.contains(&(idx as TerminalIndex)) {
            let name = if terminal.name.is_empty() {
                format!("pattern '{}'", terminal.patterns.join("|"))
            } else {
                format!(
                    "'{}' with pattern '{}'",
                    terminal.name,
                    terminal.patterns.join("|")
                )
            };
            bail!(
                "terminal {name} can never match: longest-match scanning with \
                 lowest-index tie-breaking lets an overlapping terminal pattern \
                 always win — declare the shadowing pattern first or restructure \
                 the two patterns so they do not overlap"
            );
        }
    }

    Ok(())
}

/// Compiles the scanner of a grammar: character classes, one DFA per
/// scanner state, switches and skip lists.
pub fn compile_scanner(cfg: &Cfg) -> Result<CompiledScanner> {
    // 1. Collect all base character sets globally so that every state's DFA
    //    shares one class partition (and one `classify` function).
    let mut base_sets = vec![unicode_whitespace_ranges()];
    for terminal in &cfg.terminals {
        for pattern in terminal_patterns(terminal) {
            let ast = compile_pattern(&pattern)?;
            base_sets.extend(collect_base_sets(&ast));
        }
    }
    base_sets.sort();
    base_sets.dedup();
    let class_set = ClassSet::from_base_sets(&base_sets);

    // 2. One minimized DFA per scanner state.
    let mut dfas: Vec<CompiledDfa> = vec![];
    for state_idx in 0..cfg.scanner_states.len() {
        dfas.push(compile_state_dfa(cfg, state_idx, &class_set)?);
    }

    // 3. Terminal-triggered switches (state names resolved to indices).
    let state_index: BTreeMap<&str, usize> = cfg
        .scanner_states
        .iter()
        .enumerate()
        .map(|(idx, state)| (state.name.as_str(), idx))
        .collect();
    let mut switches: Vec<Vec<CompiledSwitch>> = vec![];
    for state in &cfg.scanner_states {
        let mut state_switches: Vec<CompiledSwitch> = vec![];
        for transition in &state.transitions {
            let action = match &transition.action {
                crate::grammar::StateSwitchAction::Enter(name) => {
                    CompiledSwitchAction::Enter(resolve_state(&state_index, name)?)
                }
                crate::grammar::StateSwitchAction::Push(name) => {
                    CompiledSwitchAction::Push(resolve_state(&state_index, name)?)
                }
                crate::grammar::StateSwitchAction::Pop => CompiledSwitchAction::Pop,
            };
            state_switches.push(CompiledSwitch {
                trigger: transition.trigger,
                action,
            });
        }
        switches.push(state_switches);
    }

    // 4. Per-state skip lists (copied verbatim).
    let skip_tokens_by_state: Vec<Vec<TerminalIndex>> = cfg
        .scanner_states
        .iter()
        .map(|state| state.skip.clone())
        .collect();

    let scanner = CompiledScanner {
        dfas,
        switches,
        skip_tokens_by_state,
        class_set,
    };

    // 5. Reject terminals that can never be tokenized (fully shadowed by an
    //    overlapping pattern).
    verify_terminals_reachable(&scanner, cfg)?;

    Ok(scanner)
}

/// Resolves a scanner state name to its index.
fn resolve_state(index: &BTreeMap<&str, usize>, name: &str) -> Result<usize> {
    index
        .get(name)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("unknown scanner state '{name}' in switch directive"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::grammar::{ScannerState, StateSwitchAction, StateTransition};
    use crate::grammar::{BLOCK_COMMENT, FIRST_USER_TERMINAL, LINE_COMMENT};
    use crate::par_parser::parse_grammar;

    /// Short names for the sentinel values (re-exported by the scanner mod).
    use super::super::{DEAD_STATE, NOT_ACCEPTING};

    fn cfg_of(input: &str) -> Cfg {
        let grammar = parse_grammar(input).expect("grammar should parse");
        build_cfg(&grammar).expect("cfg should build")
    }

    /// The character class index containing `c`.
    fn class_index(class_set: &ClassSet, c: char) -> u32 {
        class_set
            .classes
            .iter()
            .position(|cl| cl.contains(c))
            .expect("every char belongs to a class") as u32
    }

    /// Longest-match tokenization like the runtime scanner; returns the
    /// terminal kinds or None when the input cannot be matched.
    fn tokenize(
        dfa: &CompiledDfa,
        class_set: &ClassSet,
        input: &str,
    ) -> Option<Vec<TerminalIndex>> {
        let chars: Vec<char> = input.chars().collect();
        let mut kinds: Vec<TerminalIndex> = vec![];
        let mut start = 0usize;
        while start < chars.len() {
            let mut state = 0usize;
            // (kind, index after the last accepted character)
            let mut last: Option<(TerminalIndex, usize)> = None;
            let mut i = start;
            loop {
                if i >= chars.len() {
                    break;
                }
                let cls = class_index(class_set, chars[i]);
                let next = dfa.transitions[state * dfa.num_classes as usize + cls as usize];
                if next == DEAD_STATE {
                    break;
                }
                state = next as usize;
                i += 1;
                if dfa.accept[state] != NOT_ACCEPTING {
                    last = Some((dfa.accept[state] as TerminalIndex, i));
                }
            }
            match last {
                Some((kind, end)) => {
                    kinds.push(kind);
                    start = end;
                }
                None => return None,
            }
        }
        Some(kinds)
    }

    #[test]
    fn test_escape_literal() {
        assert_eq!(escape_literal("a.+*?"), "a\\.\\+\\*\\?");
    }

    #[test]
    fn test_compile_simple_grammar() {
        let cfg = cfg_of("%start S\n%%\nS: Id;\nId: /[a-z]+/;\n");
        let scanner = compile_scanner(&cfg).unwrap();
        assert_eq!(scanner.dfas.len(), 1); // INITIAL only
        assert_eq!(scanner.switches, vec![vec![]]);
        assert_eq!(scanner.skip_tokens_by_state, vec![vec![]]);
        // The DFA accepts at least the user terminal Id (index 5).
        assert!(scanner.dfas[0]
            .accept
            .iter()
            .any(|&a| a >= FIRST_USER_TERMINAL as i32));
    }

    #[test]
    fn test_shadowed_terminal_rejected() {
        // `/[0-9]+/` (declared first, lower index) shadows `/[0-9]/` under
        // longest-match scanning: the second terminal can never be emitted.
        let cfg = cfg_of("%start S\n%%\nS: A B;\nA: /[0-9]+/;\nB: /[0-9]/;\n");
        let err = compile_scanner(&cfg).unwrap_err();
        assert!(err.to_string().contains("can never match"), "{err}");
    }

    #[test]
    fn test_disjoint_terminals_accepted() {
        // Disjoint character classes must not trip the shadowing check.
        let cfg = cfg_of(
            "%start S\n%%\nS: Word Plus Number;\nWord: /[a-z]+/; Plus: '+'; Number: /[0-9]+/;\n",
        );
        compile_scanner(&cfg).expect("disjoint terminals should compile");
    }

    #[test]
    fn test_identical_patterns_deduplicated() {
        // Two non-terminals sharing one pattern must stay compilable (the
        // transform deduplicates identical patterns into one terminal).
        let cfg = cfg_of("%start S\n%%\nS: X Y;\nX: /[0-9]/; Y: /[0-9]/;\n");
        compile_scanner(&cfg).expect("identical patterns should compile");
    }

    #[test]
    fn test_raw_string_block_comment_directive() {
        // prl.par itself declares its block comments with RAW strings
        // ('/*' '*/'); the existing comment test only covers escaped legacy
        // strings ("/\\*" "\\*/"). Reproduce the directive syntax prl's own
        // grammar uses — including the multi-comment case, which used to
        // fuse everything after the first `*/` into one greedy token.
        let cfg = cfg_of(
            r#"
%start S
%block_comment '/*' '*/'
%%
S: Id;
Id: /[a-z]+/;
"#,
        );
        let scanner = compile_scanner(&cfg).unwrap();
        let dfa = &scanner.dfas[0];
        assert_eq!(
            tokenize(dfa, &scanner.class_set, "/*y*/z"),
            Some(vec![BLOCK_COMMENT, 5]),
            "raw-string block comment must end at the first */"
        );
        // Two comments: each ends at its own `*/`, none may swallow across
        // the other. Whitespace (kind 2) is tokenized as before.
        assert_eq!(
            tokenize(dfa, &scanner.class_set, "a /*x*/ b /*y*/ c"),
            Some(vec![5, 2, BLOCK_COMMENT, 2, 5, 2, BLOCK_COMMENT, 2, 5]),
            "consecutive block comments must stay separate tokens"
        );
    }

    #[test]
    fn test_consecutive_comments_with_prl_par_scanner() {
        // Regression for the rendered-grammar round trip: transformed
        // grammars render index/provenance comments (`/* Vec<T>::New */`) on
        // nearly every rule, and several block comments per file triggered
        // the greedy-fusion bug. Tokenize a realistic fragment through
        // prl.par's own scanner (the one baked into the bootstrap parser).
        let par = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/par_parser/prl.par"
        ))
        .unwrap();
        let cfg =
            crate::grammar::transform::build_cfg(&crate::par_parser::parse_grammar(&par).unwrap())
                .unwrap();
        let scanner = compile_scanner(&cfg).unwrap();
        let dfa = &scanner.dfas[0];
        // `Term: B C /* y */;` — a comment must not extend past its own `*/`.
        let toks = tokenize(dfa, &scanner.class_set, "Term: B C /* y */;");
        assert!(toks.is_some(), "fragment must tokenize");
        let block_comments = toks
            .unwrap()
            .iter()
            .filter(|t| **t == BLOCK_COMMENT)
            .count();
        assert_eq!(block_comments, 1, "exactly one comment token expected");
    }

    #[test]
    fn test_multiple_block_comment_styles() {
        // Grammars may declare more than one comment style — Pascal has
        // both `(* *)` and `{ }`. Every directive used to overwrite the
        // previous one, so only the last style was compiled; the reported
        // failure case (Chess05.pas) then scanned `(* ... *)` as LPAREN.
        let cfg = cfg_of(
            r#"
%start S
%block_comment '(*' '*)'
%block_comment '{' '}'
%%
S: Id;
Id: /[a-z]+/;
"#,
        );
        assert_eq!(
            cfg.terminals[BLOCK_COMMENT as usize].patterns.len(),
            4,
            "both directive pairs must survive the transform"
        );
        let scanner = compile_scanner(&cfg).unwrap();
        for input in ["a (* x *) b", "a { x } b"] {
            assert_eq!(
                tokenize(&scanner.dfas[0], &scanner.class_set, input),
                Some(vec![5, 2, BLOCK_COMMENT, 2, 5]),
                "{input:?} must tokenize as one comment between the ids"
            );
        }
        // Neither style may leak into the other: an unclosed `(*` comment
        // stays a comment and must never be rescued as another terminal.
        assert!(tokenize(&scanner.dfas[0], &scanner.class_set, "a (* x b").is_none());
    }

    #[test]
    fn test_compile_comments_and_tokenization() {
        let cfg = cfg_of(
            r#"
%start S
%line_comment "//"
%block_comment "/\*" "\*/"
%%
S: Id;
Id: /[a-z]+/;
"#,
        );
        let scanner = compile_scanner(&cfg).unwrap();
        let dfa = &scanner.dfas[0];

        // Line comments extend to the end of the line (including newline).
        assert_eq!(
            tokenize(dfa, &scanner.class_set, "ab//x\n"),
            Some(vec![5, LINE_COMMENT])
        );
        // Block comments match from start pattern to the first end pattern.
        assert_eq!(
            tokenize(dfa, &scanner.class_set, "/*y*/z"),
            Some(vec![BLOCK_COMMENT, 5])
        );
        // An unclosed block comment cannot be matched.
        assert!(tokenize(dfa, &scanner.class_set, "/*y").is_none());
    }

    #[test]
    fn test_optional_pattern_matches_zero_copies() {
        // `X?` must also match zero copies; it used to compile as mandatory.
        let cfg = cfg_of("%start S\n%%\nS: W;\nW: /x[0-9]?/;\n");
        let scanner = compile_scanner(&cfg).unwrap();
        let dfa = &scanner.dfas[0];
        assert_eq!(tokenize(dfa, &scanner.class_set, "x"), Some(vec![5]));
        assert_eq!(tokenize(dfa, &scanner.class_set, "x7"), Some(vec![5]));
    }

    #[test]
    fn test_line_comment_without_newline() {
        // A line comment at end of input is accepted without a trailing newline.
        let cfg = cfg_of(
            r#"
%start S
%line_comment "//"
%%
S: Id;
Id: /[a-z]+/;
"#,
        );
        let scanner = compile_scanner(&cfg).unwrap();
        assert_eq!(
            tokenize(&scanner.dfas[0], &scanner.class_set, "ab//x"),
            Some(vec![5, LINE_COMMENT])
        );
    }

    #[test]
    fn test_switch_resolution() {
        let mut cfg = Cfg::default();
        cfg.scanner_states.push(ScannerState {
            name: "INITIAL".to_string(),
            ..Default::default()
        });
        cfg.scanner_states.push(ScannerState {
            name: "STRING".to_string(),
            ..Default::default()
        });
        cfg.scanner_states[0].transitions.push(StateTransition {
            trigger: 5,
            action: StateSwitchAction::Enter("STRING".to_string()),
        });
        cfg.scanner_states[1].transitions.push(StateTransition {
            trigger: 5,
            action: StateSwitchAction::Pop,
        });

        let scanner = compile_scanner(&cfg).unwrap();
        assert_eq!(scanner.switches.len(), 2);
        assert_eq!(
            scanner.switches[0][0].action,
            CompiledSwitchAction::Enter(1)
        );
        assert_eq!(scanner.switches[0][0].trigger, 5);
        assert_eq!(scanner.switches[1][0].action, CompiledSwitchAction::Pop);
    }
}
