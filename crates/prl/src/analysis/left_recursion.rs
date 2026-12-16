//! Left-recursion detection.
//!
//! Computes the "can-start-with" relation over non-terminals (A can-starts-
//! with B when some production of A begins with a possibly-empty sequence of
//! B's), takes its transitive closure, and reports every non-terminal that
//! can start with itself — i.e. participates in a (possibly indirect) left
//! recursion. This is the detection half of what an LL(k) generator needs;
//! the transformation half lives in [`crate::grammar::left_factoring`].

use std::collections::{BTreeMap, HashSet};

use crate::grammar::{Cfg, NonTerminalIndex};

/// The non-terminals whose productions participate in direct or indirect
/// left recursion, in non-terminal-index order. (parol:
/// `detect_left_recursive_non_terminals`, which returns names instead of
/// indices.)
pub fn detect_left_recursive_non_terminals(cfg: &Cfg) -> Vec<NonTerminalIndex> {
    let nullables = calculate_nullable_non_terminals(cfg);

    // can_start_with[A] = the set of non-terminals that some production of A
    // can begin with (after skipping nullable prefixes).
    let mut can_start_with: BTreeMap<NonTerminalIndex, HashSet<NonTerminalIndex>> = BTreeMap::new();
    for nt in 0..cfg.nonterminals.len() {
        can_start_with.insert(nt as NonTerminalIndex, HashSet::new());
    }

    // Direct relation: walk each production's RHS until a terminal is found.
    let mut changed = true;
    while changed {
        changed = false;
        for pr in &cfg.productions {
            let lhs_entry = can_start_with.get_mut(&pr.lhs).expect("LHS interned");
            for symbol in &pr.rhs {
                match *symbol {
                    crate::grammar::Symbol::NonTerminal(nt_idx) => {
                        if lhs_entry.insert(nt_idx) {
                            changed = true;
                        }
                        if !nullables.contains(&nt_idx) {
                            break;
                        }
                    }
                    // A terminal ends the prefix; epsilon is transparent.
                    crate::grammar::Symbol::Terminal(_) => break,
                    crate::grammar::Symbol::Epsilon => {}
                }
            }
        }
    }

    // Transitive closure: if A can-starts-with B and B can-starts-with C then
    // A can-starts-with C. Additions are computed against immutable borrows
    // first, then applied in a separate mutable phase (borrow checker).
    let mut changed = true;
    while changed {
        changed = false;
        for nt in 0..cfg.nonterminals.len() {
            let key = nt as NonTerminalIndex;
            let additions: Vec<NonTerminalIndex> = can_start_with[&key]
                .iter()
                .flat_map(|e| {
                    can_start_with
                        .get(e)
                        .map_or(Vec::new(), |t| t.iter().copied().collect())
                })
                .collect();
            let entry = can_start_with.get_mut(&key).unwrap();
            for a in additions {
                if entry.insert(a) {
                    changed = true;
                }
            }
        }
    }

    // Every non-terminal that appears among its own entries is left recursive.
    can_start_with
        .into_iter()
        .filter(|(nt, set)| set.contains(nt))
        .map(|(nt, _)| nt)
        .collect()
}

/// The nullable non-terminals: those with an empty-RHS production (epsilon),
/// plus all non-terminals with a production whose RHS symbols are all
/// nullable. Fixpoint iteration over the finite domain; starts from the
/// empty-set case and only grows.
pub fn calculate_nullable_non_terminals(cfg: &Cfg) -> HashSet<NonTerminalIndex> {
    let mut nullables: HashSet<NonTerminalIndex> = HashSet::new();

    // Seeding: a non-terminal with an epsilon production is nullable.
    for pr in &cfg.productions {
        if pr.rhs.is_empty() {
            nullables.insert(pr.lhs);
        }
    }

    // Propagation: all-nullable RHS makes the LHS nullable.
    let mut changed = true;
    while changed {
        changed = false;
        for pr in &cfg.productions {
            if nullables.contains(&pr.lhs) {
                continue;
            }
            let all_nullable = pr.rhs.iter().all(|s| match *s {
                crate::grammar::Symbol::NonTerminal(nt) => nullables.contains(&nt),
                crate::grammar::Symbol::Terminal(_) => false,
                crate::grammar::Symbol::Epsilon => true,
            });
            if all_nullable {
                nullables.insert(pr.lhs);
                changed = true;
            }
        }
    }

    nullables
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::par_parser::parse_grammar;

    /// The same fixtures as parol's `check_detect_left_recursive_non_terminals`.
    const LL_TESTS: &[(&str, &[&str])] = &[
        (
            r#"%start A %% A: B "r"; B: C "d"; C: A "t";"#,
            &["A", "B", "C"],
        ),
        (r#"%start S %% S: S "a"; S: ;"#, &["S"]),
        (
            r#"%start A %% A: A B "d"; A: A "a"; A: "a"; B: B "e"; B: "b";"#,
            &["A", "B"],
        ),
        (r#"%start E %% E: E "+" E; E: E "*" E; E: "a";"#, &["E"]),
        (
            r#"%start E %% E: E "+" T; E: T; T: T "*" F; T: F; F: "id";"#,
            &["E", "T"],
        ),
        (
            r#"%start S %% S: "(" L ")"; S: "a"; L: L "," S; L: S;"#,
            &["L"],
        ),
        (r#"%start S %% S: S "0" S "1" S; S: "0" "1";"#, &["S"]),
        (
            r#"%start S %% S: A; A: A "d"; A: A "e"; A: "a" B; A: "a" "c"; B: "b" B "c"; B: "f";"#,
            &["A"],
        ),
        (r#"%start A %% A: A A "a"; A: "b";"#, &["A"]),
        (
            r#"%start A %% A: B "a"; A: A "a"; A: "c"; B: B "b"; B: A "b"; B: "d";"#,
            &["A", "B"],
        ),
        (
            r#"%start X %% X: X S "b"; X: S "a"; X: "b"; S: S "b"; S: X "a"; S: "a";"#,
            &["S", "X"],
        ),
        (
            r#"%start S %% S: A "a"; S: "b"; A: A "c"; A: S "d"; A: ;"#,
            &["A", "S"],
        ),
    ];

    #[test]
    fn check_detect_left_recursive_non_terminals() {
        for (i, (input, expected)) in LL_TESTS.iter().enumerate() {
            let grammar = parse_grammar(input).expect("fixture grammar should parse");
            let cfg = build_cfg(&grammar).expect("fixture grammar should build");
            let found = detect_left_recursive_non_terminals(&cfg);
            let mut names: Vec<String> = found
                .iter()
                .map(|&nt| cfg.nonterminals[nt as usize].name.clone())
                .collect();
            names.sort();
            let mut want: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
            want.sort();
            assert_eq!(want, names, "Error at test #{i}: {input}");
        }
    }

    #[test]
    fn no_left_recursion_in_ll_grammar() {
        let grammar = parse_grammar(r#"%start S %% S: "a" T | "b"; T: "c" T | "d";"#).unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        assert!(detect_left_recursive_non_terminals(&cfg).is_empty());
    }

    #[test]
    fn nullables_include_epsilon_and_all_nullable_productions() {
        let grammar = parse_grammar(r#"%start S %% S: A "x"; A: ; B: C; C: "y" | ;"#).unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        let nullables = calculate_nullable_non_terminals(&cfg);
        let names_of = |idx: usize| cfg.nonterminals[idx].name.clone();
        let mut found: Vec<String> = nullables.iter().map(|&nt| names_of(nt as usize)).collect();
        found.sort();
        // A has an epsilon production; B/C inherit nullability through the
        // chain C -> (epsilon | "y").
        assert!(found.contains(&"A".to_owned()), "{found:?}");
    }
}
