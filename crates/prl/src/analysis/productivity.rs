//! Productivity analysis.
//!
//! A non-terminal is *productive* when it can derive a finite string of
//! terminals; it is non-productive otherwise (it participates in a derivation
//! cycle with no terminal escape, or its only routes lead to non-productive
//! non-terminals). Such non-terminals make a grammar's parse ambiguous-or-
//! infinite-prone territory: an LL(k) generator needs them gone, and they are
//! the typical culprit when parsing hangs on cyclic inputs.
//!
//! The computation is a monotone boolean fixpoint (parol parity:
//! `analysis::productivity::non_productive_non_terminals`): an alternative
//! makes its LHS productive once every non-terminal in its RHS is already
//! productive — and an alternative consisting only of terminals (or being
//! empty) is always productive, regardless of the others. Terminals do not
//! constrain productivity; non-terminals alone do.

use crate::grammar::{Cfg, NonTerminalIndex, Symbol};
use log::debug;

/// The non-productive non-terminals, in non-terminal-index order. (parol
/// returns names instead of indices.)
pub fn non_productive_non_terminals(cfg: &Cfg) -> Vec<NonTerminalIndex> {
    let n = cfg.nonterminals.len();
    let mut productive = vec![false; n];

    let mut changed = true;
    while changed {
        changed = false;
        for pr in &cfg.productions {
            let lhs = pr.lhs as usize;
            if productive[lhs] {
                continue;
            }
            // Every RHS symbol must be a terminal (or epsilon) or an already
            // productive non-terminal. Terminals/epsilon pass the check, so
            // all-terminal and empty alternatives are always productive.
            let derives_terminals = pr.rhs.iter().all(|s| match *s {
                Symbol::Terminal(_) | Symbol::Epsilon => true,
                Symbol::NonTerminal(nt) => productive[nt as usize],
            });
            if derives_terminals {
                productive[lhs] = true;
                changed = true;
            }
        }
    }

    debug!(
        "productivity: {} of {} non-terminals non-productive",
        n - productive.iter().filter(|&&p| p).count(),
        n
    );

    (0..n)
        .filter(|&i| !productive[i])
        .map(|i| i as NonTerminalIndex)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::par_parser::parse_grammar;

    fn productive_names(cfg: &Cfg, non_productive: &[NonTerminalIndex]) -> Vec<String> {
        non_productive
            .iter()
            .map(|&nt| cfg.nonterminals[nt as usize].name.clone())
            .collect()
    }

    #[test]
    fn terminal_grammar_is_fully_productive() {
        let grammar = parse_grammar("%start S\n%%\nS: A; A: \"x\" | ;\n").unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        assert!(non_productive_non_terminals(&cfg).is_empty());
    }

    #[test]
    fn cyclic_non_terminals_are_non_productive() {
        // T and U only derive each other — no way to reach terminals. S hangs
        // off T, so it inherits the dead end and is non-productive too.
        let grammar = parse_grammar("%start S\n%%\nS: T; T: U; U: T;\n").unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        let mut found = productive_names(&cfg, &non_productive_non_terminals(&cfg));
        let mut want = vec!["S".to_owned(), "T".to_owned(), "U".to_owned()];
        want.sort();
        found.sort();
        assert_eq!(want, found);
    }

    #[test]
    fn terminal_only_alternative_makes_rhs_productive() {
        // The classic left-recursive expression rule: the second alternative
        // derives terminals on its own, so E is productive even though its
        // first alternative is self-referential. (parol treats this the same.)
        let grammar = parse_grammar("%start E\n%%\nE: E \"+\" T | \"a\"; T: \"x\";\n").unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        assert!(non_productive_non_terminals(&cfg).is_empty());
    }

    #[test]
    fn unreachable_but_unproductive_is_reported() {
        // V is not referenced from S, yet it has no terminal route — parol's
        // equation system covers every non-terminal, and so does this.
        let grammar = parse_grammar("%start S\n%%\nS: \"a\"; W: V; V: W;\n").unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        let mut found = productive_names(&cfg, &non_productive_non_terminals(&cfg));
        let mut want = vec!["V".to_owned(), "W".to_owned()];
        want.sort();
        found.sort();
        assert_eq!(want, found);
    }

    #[test]
    fn partially_productive_cycle() {
        // A survives through its alternative B (all terminals); C and D form
        // a dead cycle — both are non-productive since neither reaches a
        // terminal route.
        let grammar =
            parse_grammar("%start S\n%%\nS: A; A: B | C; B: \"x\"; C: D; D: C;\n").unwrap();
        let cfg = build_cfg(&grammar).unwrap();
        let found = productive_names(&cfg, &non_productive_non_terminals(&cfg));
        let mut want = vec!["C".to_owned(), "D".to_owned()];
        want.sort();
        assert_eq!(want, found);
    }
}
