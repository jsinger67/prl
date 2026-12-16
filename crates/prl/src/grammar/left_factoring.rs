//! Left-factoring transformation.
//!
//! Parol parity: `parol::transformation::left_factoring`. Repeatedly finds
//! the longest left prefix shared by at least two alternatives of a
//! non-terminal and factors it out into a new auxiliary production
//! (`A -> P A'` plus `A' -> S1 | S2 | ...`), iterating until no alternative
//! pair shares a prefix anymore. Like parol's, this removes left recursion
//! that arises from *shared prefixes* across alternatives; a recursion that
//! survives as the sole alternative of its LHS is not dissolved (parol's
//! output for such grammars keeps it, and so does this port — verified
//! byte-identical against parol's `left-factor` tool).
//!
//! The port works prl's index-based model: names live in a parallel list of
//! non-terminals that grows as auxiliary suffix productions are introduced,
//! and productions carry per-symbol attributes in a separate vector. Prefix
//! comparison uses symbol identity only (as parol does — the prefix is
//! computed from symbols, attributes travel with their own alternative).

use std::collections::HashMap;
use std::hash::Hash;

use log::trace;

use crate::grammar::{
    Cfg, NonTerminal, NonTerminalIndex, Production, Symbol, SymbolAttribute, Terminal, TerminalKind,
};

/// Find the longest common prefix among all candidate right-hand sides.
/// Needs at least two candidates sharing a prefix of length ≥ 1.
fn find_prefix<T: Eq + Hash + Clone>(candidates: &[Vec<T>]) -> Vec<T> {
    fn find_prefix_at<T: Eq + Hash + Clone>(candidates: &[Vec<T>], n: usize) -> Vec<T> {
        let candidates_with_len_n: Vec<&[T]> = candidates
            .iter()
            .filter(|c| c.len() >= n)
            .map(|c| &c[..n])
            .collect();

        if candidates_with_len_n.len() < 2 {
            // We need at least two items that share the same prefix.
            return vec![];
        }

        let mut groups: HashMap<&[T], usize> = HashMap::new();
        for c in &candidates_with_len_n {
            *groups.entry(c).or_insert(0) += 1;
        }

        // The prefix is only useful if a group contains more than one member.
        groups
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map_or(vec![], |(k, v)| if v > 1 { k.to_vec() } else { vec![] })
    }

    fn find_longest_prefix<T: Eq + Hash + Clone>(candidates: &[Vec<T>], n: usize) -> Vec<T> {
        let p1 = find_prefix_at(candidates, n);
        let p2 = find_prefix_at(candidates, n + 1);
        match (&p1[..], &p2[..]) {
            (&[], &[]) => vec![],
            (_, &[]) => p1,
            (_, _) => {
                let p3 = find_longest_prefix(candidates, n + 2);
                if p3.is_empty() {
                    p2
                } else {
                    p3
                }
            }
        }
    }

    find_longest_prefix(candidates, 1)
}

/// Finds the longest left prefixes in rules given. Can be used to factor out
/// these left prefixes later. Groups by LHS and returns one entry per group
/// with a non-empty shared prefix (as parol does).
fn find_longest_prefixes(working: &WorkingSet) -> Vec<(NonTerminalIndex, Vec<Symbol>)> {
    let mut groups: HashMap<NonTerminalIndex, Vec<&Production>> = HashMap::new();
    for pr in &working.productions {
        groups.entry(pr.lhs).or_default().push(pr);
    }

    let mut result = vec![];
    for (lhs, group) in groups {
        let prefix = find_prefix(&group.iter().map(|pr| pr.rhs.clone()).collect::<Vec<_>>());
        if !prefix.is_empty() {
            result.push((lhs, prefix));
        }
    }
    result.sort_by_key(|(lhs, _)| *lhs); // deterministic output order (parol's HashMap fold is not)
    result
}

/// The working state of the transformation: productions, the non-terminal
/// name table that grows with every new auxiliary production, and the terminal
/// table (for trace rendering).
struct WorkingSet {
    productions: Vec<Production>,
    nonterminals: Vec<NonTerminal>,
    terminals: Vec<Terminal>,
}

impl WorkingSet {
    fn from_cfg(cfg: &Cfg) -> Self {
        Self {
            productions: cfg.productions.clone(),
            nonterminals: cfg.nonterminals.clone(),
            terminals: cfg.terminals.clone(),
        }
    }

    /// Look up (or create) a non-terminal by name and return its index.
    fn intern(&mut self, name: &str) -> NonTerminalIndex {
        if let Some(pos) = self.nonterminals.iter().position(|nt| nt.name == name) {
            return pos as NonTerminalIndex;
        }
        self.nonterminals.push(NonTerminal {
            name: name.to_owned(),
        });
        (self.nonterminals.len() - 1) as NonTerminalIndex
    }

    fn name_of(&self, nt: NonTerminalIndex) -> &str {
        &self.nonterminals[nt as usize].name
    }

    /// Generate a new unique name avoiding collisions with `exclusions`.
    /// Takes a preferred name; if it collides, an increasing numeric suffix is
    /// appended. If the preferred name already carries a numeric suffix,
    /// counting continues from there (parol's `generate_name`).
    fn generate_name(&self, exclusions: &[String], preferred_name: &str) -> String {
        if !exclusions.contains(&preferred_name.to_owned()) {
            return preferred_name.to_owned();
        }
        // Split off an existing numeric suffix ("ExprSuffix3" -> "ExprSuffix", 3).
        let (start_num, prefix) = match preferred_name.trim_end_matches(char::is_numeric) {
            trimmed if !trimmed.is_empty() && trimmed.len() < preferred_name.len() => (
                preferred_name[trimmed.len()..]
                    .parse::<usize>()
                    .unwrap_or(1),
                trimmed.to_owned(),
            ),
            _ => (0, preferred_name.to_owned()),
        };
        let mut num = start_num;
        loop {
            num += 1;
            let candidate = format!("{prefix}{num}");
            if !exclusions.contains(&candidate) {
                return candidate;
            }
        }
    }

    /// The names of all non-terminals referenced so far (LHSes and RHS NTs),
    /// used as collision exclusions when generating new names.
    fn var_names(&self) -> Vec<String> {
        let mut acc: Vec<String> = vec![];
        for pr in &self.productions {
            let name = self.name_of(pr.lhs).to_owned();
            if !acc.contains(&name) {
                acc.push(name);
            }
            for symbol in &pr.rhs {
                if let Symbol::NonTerminal(nt) = *symbol {
                    let n = self.name_of(nt).to_owned();
                    if !acc.contains(&n) {
                        acc.push(n);
                    }
                }
            }
        }
        acc
    }

    fn render_all(&self) -> String {
        self.productions
            .iter()
            .map(|pr| render_production(self, pr))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Render one production for tracing: `Name /* Vec<T>::Push */: ...;` (the
/// RHS rendering delegates to the conversions module via a minimal wrapper).
fn render_production(working: &WorkingSet, pr: &Production) -> String {
    let name = working.name_of(pr.lhs);
    let lhs = match pr.attribute {
        None => name.to_owned(),
        Some(attr) => format!("{name} /* {} */", attribute_label(attr)),
    };
    let rhs: Vec<String> = pr
        .rhs
        .iter()
        .map(|s| match *s {
            Symbol::NonTerminal(nt) => working.name_of(nt).to_owned(),
            Symbol::Terminal(t) => {
                let term = &working.terminals[t as usize];
                if term.patterns.is_empty() {
                    term.name.clone()
                } else {
                    let d = match term.kind {
                        TerminalKind::Legacy => "\"",
                        TerminalKind::Raw => "'",
                        TerminalKind::Regex => "/",
                    };
                    format!("{d}{}{d}", term.patterns[0])
                }
            }
            Symbol::Epsilon => "\u{03B5}".to_owned(),
        })
        .collect();
    format!("{lhs}: {};", rhs.join(" "))
}

fn attribute_label(attr: crate::grammar::ProdAttribute) -> &'static str {
    use crate::grammar::ProdAttribute as A;
    match attr {
        A::VecPush => "Vec<T>::Push",
        A::VecNew => "Vec<T>::New",
        A::OptionSome => "Option<T>::Some",
        A::OptionNone => "Option<T>::None",
    }
}

/// Applies left-factoring to the given grammar (parol's public API).
pub fn left_factor(cfg: &Cfg) -> Cfg {
    let mut working = WorkingSet::from_cfg(cfg);

    trace!("Iteration 0\n{}", working.render_all());

    let mut modified = true;
    let mut iteration = 0;
    while modified {
        modified = false;
        iteration += 1;

        for (lhs, prefix) in find_longest_prefixes(&working) {
            // Split the alternatives of this non-terminal out, remembering the
            // position of the first one (the transformed rules take its place,
            // as parol's apply_rule_transformation does).
            let mut affected: Vec<Production> = vec![];
            let mut upper: Vec<Production> = vec![];
            let mut insert_at = 0;
            let mut seen_position = false;
            for pr in working.productions.iter().cloned() {
                if pr.lhs == lhs {
                    affected.push(pr);
                    if !seen_position {
                        insert_at = upper.len();
                        seen_position = true;
                    }
                } else {
                    upper.push(pr);
                }
            }

            if affected.is_empty() {
                continue; // cannot happen: the prefix was found on this group
            }

            let transformed = factor_out(&mut working, lhs, &prefix, affected);
            modified = true;

            working.productions.clear();
            working
                .productions
                .extend(upper[..insert_at].iter().cloned());
            working.productions.extend(transformed);
            working
                .productions
                .extend(upper[insert_at..].iter().cloned());
        }

        if modified {
            trace!("Iteration {iteration}\n{}", working.render_all());
        }
    }

    Cfg {
        start: cfg.start,
        productions: working.productions,
        terminals: cfg.terminals.clone(),
        nonterminals: working.nonterminals,
        scanner_states: cfg.scanner_states.clone(),
        nt_types: cfg.nt_types.clone(),
        t_type: cfg.t_type.clone(),
        user_types: cfg.user_types.clone(),
        allow_unmatched: cfg.allow_unmatched,
    }
}

/// Factor the shared `prefix` out of one non-terminal's alternatives:
/// every alternative `A -> prefix suffix` becomes two productions —
/// `A -> prefix A'` and `A' -> suffix` (one per distinct suffix). Alternatives
/// that do not start with the prefix pass through unchanged.
fn factor_out(
    working: &mut WorkingSet,
    lhs: NonTerminalIndex,
    prefix: &[Symbol],
    rules: Vec<Production>,
) -> Vec<Production> {
    assert!(
        !rules.is_empty(),
        "Internal error: expected a non-empty production list in factor_out"
    );

    let exclusions = working.var_names();
    let suffix_rule_name =
        working.generate_name(&exclusions, &format!("{}Suffix", working.name_of(lhs)));
    let suffix_nt = working.intern(&suffix_rule_name);

    // A -> prefix A' (goes first, as parol does).
    let mut prefix_rhs = prefix.to_vec();
    prefix_rhs.push(Symbol::NonTerminal(suffix_nt));
    let prefix_len = prefix_rhs.len();
    let prefix_rule = Production {
        lhs,
        rhs: prefix_rhs,
        attributes: vec![SymbolAttribute::default(); prefix_len],
        attribute: None,
    };

    // A' -> suffix (per alternative); unchanged alternatives pass through.
    let mut result = vec![];
    for pr in rules {
        if pr.rhs.len() >= prefix.len() && pr.rhs[..prefix.len()] == *prefix {
            result.push(Production {
                lhs: suffix_nt,
                rhs: pr.rhs[prefix.len()..].to_vec(),
                attributes: pr.attributes[prefix.len()..].to_vec(),
                attribute: pr.attribute,
            });
        } else {
            result.push(pr);
        }
    }

    result.insert(0, prefix_rule);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_find_prefix_on_empty() {
        let candidates: Vec<Vec<i32>> = vec![vec![]];
        assert!(find_prefix(&candidates).is_empty());
    }

    #[test]
    fn check_find_prefix_on_single() {
        // There is no common prefix for just one single sequence.
        let candidates = vec![vec![1, 2, 3]];
        assert!(find_prefix(&candidates).is_empty());
    }

    #[test]
    fn check_find_prefix_on_diffs() {
        let candidates = vec![vec![4, 5], vec![1, 2, 3]];
        assert!(find_prefix(&candidates).is_empty());
    }

    #[test]
    fn check_find_prefix_1() {
        let candidates = vec![
            vec![1, 2, 3, 4, 5],
            vec![2, 3, 4, 5],
            vec![1, 2, 3, 5],
            vec![1, 2, 6, 5],
        ];
        assert_eq!(find_prefix(&candidates), vec![1, 2, 3]);
    }

    #[test]
    fn check_find_prefix_2() {
        let candidates = vec![vec![1, 2, 3, 5], vec![1, 2, 6, 5]];
        assert_eq!(find_prefix(&candidates), vec![1, 2]);
    }

    #[test]
    fn left_factor_factors_shared_prefix() {
        // Parity with parol's output for this grammar: the shared prefix `E`
        // becomes E -> E ESuffix with one suffix alternative per branch.
        // (The algorithm factors out prefixes shared by ≥2 alternatives; it
        // does not dissolve a recursion that survives as the only alternative
        // of its LHS — parol behaves identically.)
        let grammar = crate::par_parser::parse_grammar(
            "%start E\n%%\nE: E \"+\" T | E \"-\" T;\nT: \"x\" | \"y\";\n",
        )
        .unwrap();
        let cfg = crate::grammar::transform::build_cfg(&grammar).unwrap();
        let factored = left_factor(&cfg);

        let names: Vec<String> = factored
            .nonterminals
            .iter()
            .map(|nt| nt.name.clone())
            .collect();
        assert!(names.contains(&"ESuffix".to_owned()), "{names:?}");

        // E collapses to the single prefix production `E -> E ESuffix`;
        // the branches move into the suffix non-terminal.
        let e_rules: Vec<&Production> = factored
            .productions
            .iter()
            .filter(|pr| pr.lhs == 0)
            .collect();
        assert_eq!(e_rules.len(), 1, "{names:?}");
        let suffix_idx = names.iter().position(|n| n == "ESuffix").unwrap();
        assert_eq!(
            e_rules[0].rhs,
            vec![
                Symbol::NonTerminal(0),
                Symbol::NonTerminal(suffix_idx as u16)
            ]
        );
        // The suffix non-terminal carries both branches.
        let suffix_rules: Vec<_> = factored
            .productions
            .iter()
            .filter(|pr| pr.lhs as usize == suffix_idx)
            .collect();
        assert_eq!(suffix_rules.len(), 2);
    }

    #[test]
    fn left_factor_noop_without_shared_prefixes() {
        // No two alternatives share a left prefix, so nothing changes.
        let grammar =
            crate::par_parser::parse_grammar("%start E\n%%\nE: X \";\"; X: E \"|\" | \"1\";\n")
                .unwrap();
        let cfg = crate::grammar::transform::build_cfg(&grammar).unwrap();
        let factored = left_factor(&cfg);
        assert_eq!(factored.productions.len(), cfg.productions.len());
        assert_eq!(factored.nonterminals.len(), cfg.nonterminals.len());
    }

    #[test]
    fn left_factor_idempotent_on_ll_grammar() {
        let grammar = crate::par_parser::parse_grammar(
            "%start S\n%%\nS: \"a\" B | \"b\"; B: \"c\" B | \"d\";\n",
        )
        .unwrap();
        let cfg = crate::grammar::transform::build_cfg(&grammar).unwrap();
        let factored = left_factor(&cfg);
        // No shared prefixes remain.
        assert!(find_longest_prefixes(&WorkingSet {
            productions: factored.productions.clone(),
            nonterminals: factored.nonterminals.clone(),
            terminals: cfg.terminals.clone(),
        })
        .is_empty());
    }
}
