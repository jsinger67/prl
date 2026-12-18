//! Tests for the AST → Cfg transformation (EBNF expansion, terminal
//! collection, scanner state resolution).

use prl::grammar::transform::build_cfg;
use prl::grammar::*;
use prl::par_parser::parse_grammar;

/// Resolves a path relative to the parol repository, used by some tests as an
/// external grammar corpus. Tests run with cwd = crates/prl, so a sibling
/// checkout sits at ../../../parol (https://github.com/jsinger67/parol).
/// Returns `None` when that checkout is absent, letting these tests skip on
/// machines without it instead of failing the suite.
fn parol_path(relative: &str) -> Option<String> {
    let path = format!("../../../parol/{relative}");
    std::path::Path::new(&path).exists().then_some(path)
}

/// Finds a non-terminal index by name.
fn nt_idx(cfg: &Cfg, name: &str) -> usize {
    cfg.nonterminals
        .iter()
        .position(|nt| nt.name == name)
        .unwrap_or_else(|| panic!("non-terminal '{name}' not found"))
}

/// Finds a terminal by role.
fn terminal_by_role(cfg: &Cfg, role: TerminalRole) -> &Terminal {
    cfg.terminals
        .iter()
        .find(|t| t.role == role)
        .unwrap_or_else(|| panic!("terminal with role {role:?} not found"))
}

/// Finds a terminal by declared name.
fn terminal_by_name<'a>(cfg: &'a Cfg, name: &str) -> Option<&'a Terminal> {
    cfg.terminals.iter().find(|t| t.name == name)
}

#[test]
fn test_ebnf_expansion() {
    let input = r#"
%start Start
%%
Start: "a" { "b" } [ "e" ] ( "c" | "d" ) ;
Plus: "\+";
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    // --- terminals: fixed reserved layout 0..4, then user terminals ---
    assert_eq!(cfg.terminals.len(), 11);
    assert!(matches!(
        cfg.terminals[EOI as usize].role,
        TerminalRole::Eoi
    ));
    assert!(matches!(
        cfg.terminals[NEW_LINE as usize].role,
        TerminalRole::NewLine
    ));
    assert!(matches!(
        cfg.terminals[WHITESPACE as usize].role,
        TerminalRole::Whitespace
    ));
    // Comment slots exist but are empty (no directives).
    let lc = &cfg.terminals[LINE_COMMENT as usize];
    assert!(matches!(lc.role, TerminalRole::LineComment));
    assert!(lc.patterns.is_empty());
    let bc = &cfg.terminals[BLOCK_COMMENT as usize];
    assert!(matches!(bc.role, TerminalRole::BlockComment));
    assert!(bc.patterns.is_empty());
    // "Plus: "\+"" is an ordinary non-terminal with a unit production to a
    // terminal; the terminal gets its name from the naming pass.
    let plus_nt = nt_idx(&cfg, "Plus") as NonTerminalIndex;
    let plus_prods: Vec<_> = cfg
        .productions
        .iter()
        .filter(|p| p.lhs == plus_nt)
        .collect();
    assert_eq!(plus_prods.len(), 1);
    assert_eq!(plus_prods[0].rhs.len(), 1);
    let plus = terminal_by_name(&cfg, "Plus").expect("Plus terminal");
    assert_eq!(plus.patterns, vec!["\\+".to_string()]);
    assert_eq!(plus.kind, TerminalKind::Legacy);

    // --- non-terminals: start first, then auxiliaries in creation order ---
    assert_eq!(cfg.start, 0);
    assert_eq!(cfg.nonterminals[0].name, "Start");
    assert_eq!(
        cfg.nonterminals[nt_idx(&cfg, "StartList")].name,
        "StartList"
    );
    assert_eq!(cfg.nonterminals[nt_idx(&cfg, "StartOpt")].name, "StartOpt");
    assert_eq!(
        cfg.nonterminals[nt_idx(&cfg, "StartGroup")].name,
        "StartGroup"
    );

    // --- the Start production ---
    let start_idx = 0;
    let start_prod = cfg
        .productions
        .iter()
        .find(|p| p.lhs == start_idx as NonTerminalIndex)
        .expect("Start production");
    assert_eq!(start_prod.rhs.len(), 4);
    assert!(matches!(start_prod.rhs[0], Symbol::Terminal(_)));
    assert!(matches!(start_prod.rhs[1], Symbol::NonTerminal(_)));
    assert!(matches!(start_prod.rhs[2], Symbol::NonTerminal(_)));
    assert!(matches!(start_prod.rhs[3], Symbol::NonTerminal(_)));
    // Reference attributes: Vec for the list, Option for the optional, none
    // for the group auxiliary reference.
    assert_eq!(
        start_prod.attributes[1].ref_attribute,
        Some(RefAttribute::Vec)
    );
    assert_eq!(
        start_prod.attributes[2].ref_attribute,
        Some(RefAttribute::Option)
    );
    assert_eq!(start_prod.attributes[3].ref_attribute, None);

    // --- List auxiliary: Push (body + self) and New (epsilon) ---
    let list_idx = nt_idx(&cfg, "StartList") as NonTerminalIndex;
    let mut push = None;
    let mut new = None;
    for p in cfg.productions.iter().filter(|p| p.lhs == list_idx) {
        match p.attribute {
            Some(ProdAttribute::VecPush) => push = Some(p),
            Some(ProdAttribute::VecNew) => new = Some(p),
            _ => panic!("unexpected attribute on list production"),
        }
    }
    let push = push.expect("VecPush production");
    assert_eq!(push.rhs.len(), 2);
    assert!(matches!(push.rhs[0], Symbol::Terminal(_))); // "b"
    assert_eq!(push.rhs[1], Symbol::NonTerminal(list_idx)); // self reference
    let new = new.expect("VecNew production");
    assert!(new.rhs.is_empty());

    // --- Opt auxiliary: Some (body) and None (epsilon) ---
    let opt_idx = nt_idx(&cfg, "StartOpt") as NonTerminalIndex;
    let opt_prods: Vec<_> = cfg
        .productions
        .iter()
        .filter(|p| p.lhs == opt_idx)
        .collect();
    assert_eq!(opt_prods.len(), 2);
    let some = opt_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::OptionSome))
        .expect("OptionSome production");
    assert_eq!(some.rhs.len(), 1);
    let none = opt_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::OptionNone))
        .expect("OptionNone production");
    assert!(none.rhs.is_empty());

    // --- Group auxiliary: one production per alternative, no attributes ---
    let group_idx = nt_idx(&cfg, "StartGroup") as NonTerminalIndex;
    let group_prods: Vec<_> = cfg
        .productions
        .iter()
        .filter(|p| p.lhs == group_idx)
        .collect();
    assert_eq!(group_prods.len(), 2);
    assert!(group_prods.iter().all(|p| p.attribute.is_none()));
    assert!(group_prods.iter().all(|p| p.rhs.len() == 1));
}

/// Finds the productions of a non-terminal by name.
fn prods_of<'a>(cfg: &'a Cfg, name: &str) -> Vec<&'a Production> {
    let idx = nt_idx(cfg, name) as NonTerminalIndex;
    cfg.productions.iter().filter(|p| p.lhs == idx).collect()
}

/// Resolves the non-terminal referenced by a single-symbol production RHS.
fn single_nt_ref(prod: &Production) -> NonTerminalIndex {
    assert_eq!(prod.rhs.len(), 1, "expected exactly one symbol");
    match prod.rhs[0] {
        Symbol::NonTerminal(i) => i,
        other => panic!("expected a non-terminal reference, got {other:?}"),
    }
}

#[test]
fn test_multi_alternative_optional_lifted() {
    // `[ A | B ]` must lift the alternation into an inner group auxiliary so
    // that the Opt auxiliary keeps exactly two productions (parol model:
    // `XOpt /* Option<T>::Some */: ( A | B );`).
    let input = r#"
%start Start
%%
Start: Id [ Fun | Str ] ;
Id: /[a-z]/;
Fun: "fun";
Str: "str";
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("multi-alternative optional must transform");

    let opt_prods = prods_of(&cfg, "StartOpt");
    assert_eq!(opt_prods.len(), 2);
    let some = opt_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::OptionSome))
        .expect("OptionSome production");
    let none = opt_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::OptionNone))
        .expect("OptionNone production");
    assert!(none.rhs.is_empty());

    // The single Some production references the lifted group...
    let group_idx = single_nt_ref(some);
    // ...which is a plain non-terminal with one production per alternative.
    let group_prods = prods_of(&cfg, "StartGroup");
    assert_eq!(group_prods.len(), 2);
    assert!(group_prods.iter().all(|p| p.attribute.is_none()));
    assert_eq!(some.rhs[0], Symbol::NonTerminal(group_idx));

    // Each group production is a unit reference to one of the two body
    // non-terminals (here `Fun` / `Str`, distinct from each other).
    let mut refs: Vec<u16> = group_prods
        .iter()
        .map(|p| {
            assert_eq!(p.rhs.len(), 1);
            single_nt_ref(p)
        })
        .collect();
    refs.sort();
    refs.dedup();
    assert_eq!(refs.len(), 2, "expected two distinct body references");
}

#[test]
fn test_multi_alternative_repetition_lifted() {
    // `{ A | B }` lifts into an inner group too: the List auxiliary keeps
    // exactly one VecPush production (body + self reference) plus VecNew.
    let input = r#"
%start Start
%%
Start: Item { Num | Op } ;
Item: /[a-z]/;
Num: /[0-9]/;
Op: "+";
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("multi-alternative repetition must transform");

    let list_prods = prods_of(&cfg, "StartList");
    assert_eq!(list_prods.len(), 2);
    let push = list_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::VecPush))
        .expect("VecPush production");
    let new = list_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::VecNew))
        .expect("VecNew production");
    assert!(new.rhs.is_empty());

    // Push: lifted group + self reference.
    assert_eq!(push.rhs.len(), 2);
    let inner_idx = single_nt_ref_with(push, 0);
    assert_eq!(
        push.rhs[1],
        Symbol::NonTerminal(nt_idx(&cfg, "StartList") as u16)
    );

    // The inner group has one production per alternative.
    let group_prods: Vec<&Production> = cfg
        .productions
        .iter()
        .filter(|p| p.lhs == inner_idx)
        .collect();
    assert_eq!(group_prods.len(), 2);
    assert!(group_prods.iter().all(|p| p.attribute.is_none()));
}

/// Resolves the non-terminal referenced at position `i` of a production RHS.
fn single_nt_ref_with(prod: &Production, i: usize) -> NonTerminalIndex {
    match prod.rhs[i] {
        Symbol::NonTerminal(idx) => idx,
        other => panic!("expected a non-terminal reference at {i}, got {other:?}"),
    }
}

#[test]
fn test_ebnf_naming_counters() {
    // Two repetitions and two optionals in one production: first occurrence
    // has no suffix, later ones get 0, 1, ...
    let input = r#"
%start Start
%%
Start: { "a" } { "b" } [ "c" ] [ "d" ] ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    let names: Vec<&str> = cfg.nonterminals.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names[0], "Start");
    assert_eq!(names[1], "StartList");
    assert_eq!(names[2], "StartList0");
    assert_eq!(names[3], "StartOpt");
    assert_eq!(names[4], "StartOpt0");
}

#[test]
fn test_single_alternative_group_inlined() {
    let input = r#"
%start Start
%%
Start: "a" ( "b" | "c" ) "d" ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    // Single-alternative group... "b" | "c" has TWO alternatives, so this
    // creates a group auxiliary. Use a truly single-alternative group:
    let names: Vec<&str> = cfg.nonterminals.iter().map(|n| n.name.as_str()).collect();
    assert!(names.contains(&"StartGroup"));
}

#[test]
fn test_truly_single_group_inlined() {
    let input = r#"
%start Start
%%
Start: "a" ( "b" ) "d" ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    // No auxiliary non-terminals: the single-alternative group is inlined.
    assert_eq!(cfg.nonterminals.len(), 1);
    let start_prod = &cfg.productions[0];
    assert_eq!(start_prod.rhs.len(), 3);
    assert!(start_prod
        .rhs
        .iter()
        .all(|s| matches!(s, Symbol::Terminal(_))));
}

#[test]
fn test_calc_transform() {
    let Some(path) = parol_path("examples/calc/calc.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("calc.par");
    let grammar = parse_grammar(&input).expect("calc.par should parse");
    let cfg = build_cfg(&grammar).expect("calc.par should transform");

    // Start symbol.
    assert_eq!(cfg.nonterminals[cfg.start as usize].name, "Calc");

    // Comment terminals filled from directives.
    let lc = terminal_by_role(&cfg, TerminalRole::LineComment);
    assert_eq!(lc.patterns, vec!["//".to_string()]);
    let bc = terminal_by_role(&cfg, TerminalRole::BlockComment);
    assert_eq!(bc.patterns.len(), 2);

    // Named terminals with user types.
    let number = terminal_by_name(&cfg, "Number").expect("Number terminal");
    assert_eq!(
        number.user_type.as_deref(),
        Some("crate::calc_grammar::Number")
    );
    let plus = terminal_by_name(&cfg, "Plus").expect("Plus terminal");
    assert_eq!(plus.patterns, vec!["\\+".to_string()]);

    // Calc: { Instruction ";"^ }; -> CalcList auxiliary.
    let list_idx = nt_idx(&cfg, "CalcList") as NonTerminalIndex;
    let list_prods: Vec<_> = cfg
        .productions
        .iter()
        .filter(|p| p.lhs == list_idx)
        .collect();
    assert_eq!(list_prods.len(), 2);
    let push = list_prods
        .iter()
        .find(|p| p.attribute == Some(ProdAttribute::VecPush))
        .expect("VecPush");
    // Body: Instruction ";"^ + self reference; the cut is on the ";".
    assert_eq!(push.rhs.len(), 3);
    let instruction_idx = nt_idx(&cfg, "Instruction") as NonTerminalIndex;
    assert_eq!(push.rhs[0], Symbol::NonTerminal(instruction_idx));
    assert_eq!(push.rhs[2], Symbol::NonTerminal(list_idx));
    assert!(push.attributes[1].cut);

    // The Calc production references CalcList with a Vec attribute.
    let calc_prod = cfg
        .productions
        .iter()
        .find(|p| p.lhs == cfg.start)
        .expect("Calc production");
    assert_eq!(calc_prod.rhs.len(), 1);
    assert_eq!(calc_prod.rhs[0], Symbol::NonTerminal(list_idx));
    assert_eq!(
        calc_prod.attributes[0].ref_attribute,
        Some(RefAttribute::Vec)
    );
}

#[test]
fn test_scanner_states_transform() {
    let Some(path) = parol_path("examples/scanner_states/scanner_states.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("scanner_states.par");
    let grammar = parse_grammar(&input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    // INITIAL is index 0, STRING is index 1.
    assert_eq!(cfg.scanner_states.len(), 2);
    assert_eq!(cfg.scanner_states[0].name, "INITIAL");
    assert_eq!(cfg.scanner_states[1].name, "STRING");

    // INITIAL: on StringDelimiter -> enter STRING.
    assert_eq!(cfg.scanner_states[0].transitions.len(), 1);
    let t0 = &cfg.scanner_states[0].transitions[0];
    assert!(matches!(t0.action, StateSwitchAction::Enter(ref s) if s == "STRING"));
    assert_eq!(t0.trigger, term_idx(&cfg, "StringDelimiter"));

    // STRING: auto flags off, on StringDelimiter -> enter INITIAL.
    assert!(cfg.scanner_states[1].auto_newline_off);
    assert!(cfg.scanner_states[1].auto_ws_off);
    assert_eq!(cfg.scanner_states[1].transitions.len(), 1);
    assert!(matches!(
        cfg.scanner_states[1].transitions[0].action,
        StateSwitchAction::Enter(ref s) if s == "INITIAL"
    ));

    // Terminals with state restrictions.
    let escaped = terminal_by_name(&cfg, "Escaped").expect("Escaped terminal");
    assert_eq!(escaped.states, vec![1]); // STRING only
    let delim = terminal_by_name(&cfg, "StringDelimiter").expect("StringDelimiter terminal");
    assert_eq!(delim.states, vec![1, 0]); // <STRING, INITIAL>
    let identifier = terminal_by_name(&cfg, "Identifier").expect("Identifier terminal");
    assert!(identifier.states.is_empty()); // unrestricted
}

#[test]
fn test_skip_directive_transform() {
    let Some(path) = parol_path("crates/parol/data/valid/skip-directive.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("skip-directive.par");
    let grammar = parse_grammar(&input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    assert_eq!(cfg.scanner_states.len(), 2);
    assert_eq!(cfg.scanner_states[0].name, "INITIAL");
    assert_eq!(cfg.scanner_states[1].name, "COMMENT");

    // INITIAL skips CommentStart.
    assert_eq!(
        cfg.scanner_states[0].skip,
        vec![term_idx(&cfg, "CommentStart")]
    );
    assert!(cfg.scanner_states[0].auto_ws_off);
    assert!(matches!(
        cfg.scanner_states[0].transitions[0].action,
        StateSwitchAction::Enter(ref s) if s == "COMMENT"
    ));

    // COMMENT skips CommentStart and CommentEnd, pushes on start, pops on end.
    let mut skip = cfg.scanner_states[1].skip.clone();
    skip.sort_unstable();
    let mut expected = vec![term_idx(&cfg, "CommentStart"), term_idx(&cfg, "CommentEnd")];
    expected.sort_unstable();
    assert_eq!(skip, expected);
    assert!(cfg.scanner_states[1].auto_ws_off);
    assert!(cfg.scanner_states[1]
        .transitions
        .iter()
        .any(|t| matches!(t.action, StateSwitchAction::Push(ref s) if s == "COMMENT")));
    assert!(cfg.scanner_states[1]
        .transitions
        .iter()
        .any(|t| matches!(t.action, StateSwitchAction::Pop)));

    // CommentStart: <INITIAL, COMMENT>"(*" -> both states.
    let comment_start = terminal_by_name(&cfg, "CommentStart").expect("CommentStart");
    assert_eq!(comment_start.states, vec![0, 1]);
    // CommentEnd: <COMMENT>"*)" -> COMMENT only.
    let comment_end_term = terminal_by_name(&cfg, "CommentEnd").expect("CommentEnd");
    assert_eq!(comment_end_term.states, vec![1]);
}

/// Finds a terminal index by declared name.
fn term_idx(cfg: &Cfg, name: &str) -> TerminalIndex {
    cfg.terminals
        .iter()
        .position(|t| t.name == name)
        .unwrap_or_else(|| panic!("terminal '{name}' not found")) as TerminalIndex
}

#[test]
fn test_duplicate_pattern_dedup() {
    // Two non-terminals with unit productions to the same pattern share
    // one terminal (dedup by terminal identity).
    let input = r#"
%start Start
%%
Start: A | B ;
A: "x";
B: "x";
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    let x_index = cfg
        .terminals
        .iter()
        .position(|t| t.patterns == vec!["x".to_string()])
        .expect("x terminal") as TerminalIndex;
    let x_count = cfg
        .terminals
        .iter()
        .filter(|t| t.patterns == vec!["x".to_string()])
        .count();
    assert_eq!(x_count, 1, "duplicate pattern must be deduplicated");

    // A and B are non-terminals whose single productions reference the same
    // terminal index.
    let a_idx = nt_idx(&cfg, "A") as NonTerminalIndex;
    let b_idx = nt_idx(&cfg, "B") as NonTerminalIndex;
    let a_prod = cfg
        .productions
        .iter()
        .find(|p| p.lhs == a_idx)
        .expect("A production");
    let b_prod = cfg
        .productions
        .iter()
        .find(|p| p.lhs == b_idx)
        .expect("B production");
    assert_eq!(a_prod.rhs, vec![Symbol::Terminal(x_index)]);
    assert_eq!(b_prod.rhs, vec![Symbol::Terminal(x_index)]);
}

#[test]
fn test_lookahead_stored() {
    let input = r#"
%start Start
%%
Start: "a" ?= "b" ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let cfg = build_cfg(&grammar).expect("cfg should build");

    let start_prod = cfg
        .productions
        .iter()
        .find(|p| p.lhs == cfg.start)
        .expect("Start production");
    // The lookahead is an attribute of the symbol "a" itself.
    assert_eq!(start_prod.rhs.len(), 1);
    let la = start_prod.attributes[0]
        .lookahead
        .as_ref()
        .expect("lookahead on \"a\"");
    assert!(la.positive);
    assert_eq!(la.pattern, "b");
}

#[test]
fn test_transform_errors() {
    // Unknown %on trigger terminal.
    let input = r#"
%start Start
%on NoSuchTerminal %enter STRING
%scanner STRING { }
%%
Start: "a" ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let err = build_cfg(&grammar).unwrap_err();
    assert!(
        err.to_string().contains("NoSuchTerminal"),
        "unexpected error: {err}"
    );

    // Unknown scanner state target.
    let input = r#"
%start Start
%on Str %enter GHOST
%scanner STRING { }
%%
Str: "\"";
Start: Str ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let err = build_cfg(&grammar).unwrap_err();
    assert!(err.to_string().contains("GHOST"), "unexpected error: {err}");

    // Empty repetition.
    let input = r#"
%start Start
%%
Start: { } ;
"#;
    let grammar = parse_grammar(input).expect("grammar should parse");
    let err = build_cfg(&grammar).unwrap_err();
    assert!(err.to_string().contains("empty"), "unexpected error: {err}");
}

#[test]
fn transform_all_parol_grammars_smoke() {
    // Transform every .par file in parol's valid data directory and all
    // example grammars.
    let mut roots = vec!["../../../parol/crates/parol/data/valid"];
    let examples = "../../../parol/examples";
    if std::path::Path::new(examples).is_dir() {
        roots.push(examples);
    }

    let mut files = Vec::new();
    for root in &roots {
        let mut stack = vec![std::path::PathBuf::from(root)];
        while let Some(dir) = stack.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "par") {
                    files.push(path);
                }
            }
        }
    }

    if files.is_empty() {
        // No parol checkout next to the workspace — nothing to transform.
        eprintln!("skipped: no .par files found (parol checkout at ../../../parol missing)");
        return;
    }
    let mut failures = Vec::new();
    for file in &files {
        let input = std::fs::read_to_string(file).unwrap();
        let result = parse_grammar(&input)
            .map_err(|e| e.to_string())
            .and_then(|g| build_cfg(&g).map_err(|e| e.to_string()));
        if let Err(err) = result {
            failures.push(format!("{}: {}", file.display(), err));
        }
    }
    assert!(
        failures.is_empty(),
        "failed to transform {} grammar(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
