//! Integration tests for the FIRST(k)/FOLLOW(k) analysis.

use prl::analysis::{first_k, follow_k, KTuple};
use prl::grammar::transform::build_cfg;
use prl::grammar::*;
use prl::par_parser::parse_grammar;

/// Parses a grammar and builds the cfg.
fn cfg_of(input: &str) -> Cfg {
    let grammar = parse_grammar(input).expect("grammar should parse");
    build_cfg(&grammar).expect("cfg should build")
}

/// Finds a non-terminal index by name.
fn nt_idx(cfg: &Cfg, name: &str) -> usize {
    cfg.nonterminals
        .iter()
        .position(|nt| nt.name == name)
        .unwrap_or_else(|| panic!("non-terminal '{name}' not found"))
}

/// Finds a terminal index by its first pattern.
fn t_idx(cfg: &Cfg, pattern: &str) -> usize {
    cfg.terminals
        .iter()
        .position(|t| t.patterns.iter().any(|p| p == pattern))
        .unwrap_or_else(|| panic!("terminal with pattern '{pattern}' not found"))
}

/// Resolves a path relative to the parol repository, used by some tests as an
/// external grammar corpus. Tests run with cwd = crates/prl, so a sibling
/// checkout sits at ../../../parol (https://github.com/jsinger67/parol).
/// Returns `None` when that checkout is absent, letting these tests skip on
/// machines without it instead of failing the suite.
fn parol_path(relative: &str) -> Option<String> {
    let path = format!("../../../parol/{relative}");
    std::path::Path::new(&path).exists().then_some(path)
}

#[test]
fn test_first_follow_simple_grammar() {
    let cfg = cfg_of(
        r#"
%start Start
%%
Start: A B;
A: "x" | "y";
B: "z";
"#,
    );

    let k = 2;
    let mtix = cfg.terminals.len();
    let x = t_idx(&cfg, "x") as TerminalIndex;
    let y = t_idx(&cfg, "y") as TerminalIndex;
    let z = t_idx(&cfg, "z") as TerminalIndex;

    let first = first_k(&cfg, k);

    // FIRST(A) = {x, y}, FIRST(B) = {z}, FIRST(Start) = {xz, yz}
    assert_eq!(
        vec![
            KTuple::from_indices(k, mtix, &[x]),
            KTuple::from_indices(k, mtix, &[y])
        ],
        first.non_terminals[nt_idx(&cfg, "A")].sorted()
    );
    assert_eq!(
        vec![KTuple::from_indices(k, mtix, &[z])],
        first.non_terminals[nt_idx(&cfg, "B")].sorted()
    );
    assert_eq!(
        vec![
            KTuple::from_indices(k, mtix, &[x, z]),
            KTuple::from_indices(k, mtix, &[y, z])
        ],
        first.non_terminals[nt_idx(&cfg, "Start")].sorted()
    );

    // Per-production FIRST sets (one entry per production).
    assert_eq!(4, first.productions.len());
    assert_eq!(
        vec![KTuple::from_indices(k, mtix, &[x])],
        first.productions[1].sorted()
    );
    // FIRST of the start production Start: A B
    assert_eq!(
        vec![
            KTuple::from_indices(k, mtix, &[x, z]),
            KTuple::from_indices(k, mtix, &[y, z])
        ],
        first.productions[0].sorted()
    );

    let (result_map, follow) = follow_k(&cfg, k, &first);

    // FOLLOW(Start) = {end}, FOLLOW(A) = {z end}, FOLLOW(B) = {end}
    let end = KTuple::end(k, mtix);
    assert_eq!(
        vec![end],
        follow.non_terminals[nt_idx(&cfg, "Start")].sorted()
    );
    assert_eq!(
        vec![KTuple::from_indices(k, mtix, &[z, EOI])],
        follow.non_terminals[nt_idx(&cfg, "A")].sorted()
    );
    assert_eq!(vec![end], follow.non_terminals[nt_idx(&cfg, "B")].sorted());

    // ResultMap: one entry per non-terminal occurrence in a production.
    // Start: A B -- A at rhs index 0 (Pos sy_index 1), B at rhs index 1.
    assert_eq!(2, result_map.len());
    assert_eq!(
        Some(&follow.non_terminals[nt_idx(&cfg, "A")]),
        result_map.get(&Pos::new(0, 1))
    );
    assert_eq!(
        Some(&follow.non_terminals[nt_idx(&cfg, "B")]),
        result_map.get(&Pos::new(0, 2))
    );
}

#[test]
fn test_first_follow_option_grammar() {
    let cfg = cfg_of(
        r#"
%start Start
%%
Start: [A] "b";
A: "a";
"#,
    );

    let k = 2;
    let mtix = cfg.terminals.len();
    let a = t_idx(&cfg, "a") as TerminalIndex;
    let b = t_idx(&cfg, "b") as TerminalIndex;

    let first = first_k(&cfg, k);
    let start = nt_idx(&cfg, "Start");
    let opt = nt_idx(&cfg, "StartOpt");
    let a_nt = nt_idx(&cfg, "A");

    // FIRST(A) = {a}
    assert_eq!(
        vec![KTuple::from_indices(k, mtix, &[a])],
        first.non_terminals[a_nt].sorted()
    );

    // FIRST(StartOpt) = {a, epsilon}
    let first_opt = &first.non_terminals[opt];
    assert_eq!(2, first_opt.len());
    assert!(first_opt
        .sorted()
        .contains(&KTuple::from_indices(k, mtix, &[a])));
    assert!(first_opt.sorted().contains(&KTuple::epsilon(k, mtix)));

    // FIRST(Start) = {ab, b} -- the optional A also yields the empty case.
    let first_start = &first.non_terminals[start];
    assert_eq!(2, first_start.len());
    assert!(first_start
        .sorted()
        .contains(&KTuple::from_indices(k, mtix, &[a, b])));
    assert!(first_start
        .sorted()
        .contains(&KTuple::from_indices(k, mtix, &[b])));

    let (_result_map, follow) = follow_k(&cfg, k, &first);

    // FOLLOW(Start) = {end}; the optional's continuation is "b" then end;
    // A is followed by the same context (b, then end of input).
    let end = KTuple::end(k, mtix);
    let b_end = KTuple::from_indices(k, mtix, &[b, EOI]);
    assert_eq!(vec![end], follow.non_terminals[start].sorted());
    assert_eq!(vec![b_end], follow.non_terminals[opt].sorted());
    assert_eq!(vec![b_end], follow.non_terminals[a_nt].sorted());
}

#[test]
fn test_first_follow_self_recursive_grammar() {
    let cfg = cfg_of(
        r#"
%start Start
%%
Start: "x" Start | "y";
"#,
    );

    let k = 2;
    let mtix = cfg.terminals.len();
    let x = t_idx(&cfg, "x") as TerminalIndex;
    let y = t_idx(&cfg, "y") as TerminalIndex;

    let first = first_k(&cfg, k);
    let start = nt_idx(&cfg, "Start");

    // FIRST(Start) = {y, xy, xx} at k=2.
    let first_start = first.non_terminals[start].sorted();
    assert_eq!(3, first_start.len());
    assert!(first_start.contains(&KTuple::from_indices(k, mtix, &[x, x])));
    assert!(first_start.contains(&KTuple::from_indices(k, mtix, &[x, y])));

    let (_result_map, follow) = follow_k(&cfg, k, &first);

    // The trailing recursive occurrence yields an epsilon-suffix equation
    // with target == source, which must be skipped: FOLLOW(Start) = {end}.
    assert_eq!(
        vec![KTuple::end(k, mtix)],
        follow.non_terminals[start].sorted()
    );
}

#[test]
fn test_first_follow_calc_grammar() {
    let Some(path) = parol_path("examples/calc/calc.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("could not read calc.par");
    let cfg = cfg_of(&input);

    let k = 2;
    let mtix = cfg.terminals.len();
    let first = first_k(&cfg, k);
    let (result_map, follow) = follow_k(&cfg, k, &first);

    let calc = nt_idx(&cfg, "Calc");

    // FIRST(Calc) contains epsilon: the instruction list is optional.
    assert!(first.non_terminals[calc]
        .sorted()
        .contains(&KTuple::epsilon(k, mtix)));

    // Calc is the start symbol and nothing follows it: FOLLOW(Calc) = {end}.
    assert_eq!(
        vec![KTuple::end(k, mtix)],
        follow.non_terminals[calc].sorted()
    );

    assert!(!result_map.is_empty());
    assert_eq!(cfg.nonterminals.len(), follow.non_terminals.len());
    assert_eq!(cfg.productions.len(), first.productions.len());
}
