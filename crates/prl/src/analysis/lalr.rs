//! LALR(1) parse table construction.
//!
//! The construction runs in three steps:
//!
//! 1. *LR(0) automaton*: the canonical collection of LR(0) item sets over
//!    the augmented grammar (`S' -> S`, added internally; the augmented
//!    production never appears in the generated tables).
//! 2. *Lookahead fixed point*: each item carries a set of lookahead
//!    terminals. Lookaheads propagate through the LR(1) closure within a
//!    state and through the transitions between states, iterated until
//!    stable. This yields exactly the LALR(1) lookaheads (LR(1) states
//!    merged by their LR(0) core).
//! 3. *Action construction*: shift/reduce/accept actions per state, with
//!    the conflict resolution policy of parol: shift-reduce conflicts are
//!    resolved in favor of shifting, reduce-reduce conflicts in favor of
//!    the earlier production. Resolved conflicts are returned for
//!    diagnostics.
//!
//! EOI is treated as an ordinary terminal: the augmented item `[S' -> S.]`
//! carries the Accept action on EOI.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};

use crate::grammar::{Cfg, NonTerminalIndex, ProductionIndex, Symbol, TerminalIndex, EOI};

/// An LR(0) item: a production and the dot position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Item {
    /// The production of the item.
    pub prod: ProductionIndex,
    /// The dot position, `0..=rhs.len()`.
    pub pos: u32,
}

/// A LALR(1) parse table action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LRAction {
    /// Shift the current token and go to the given state.
    Shift(usize),
    /// Reduce by the given production.
    Reduce(ProductionIndex),
    /// Accept the input.
    Accept,
}

/// A LALR(1) parse table state.
#[derive(Debug, Clone)]
pub struct LR1State {
    /// Actions, sorted by terminal index.
    pub actions: Vec<(TerminalIndex, LRAction)>,
    /// Gotos, sorted by non-terminal index.
    pub gotos: Vec<(NonTerminalIndex, usize)>,
}

/// The complete LALR(1) parse table.
#[derive(Debug, Clone)]
pub struct LRParseTable {
    /// The states; state 0 is the start state.
    pub states: Vec<LR1State>,
}

/// A conflict detected and resolved during table construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// Shift-reduce conflict; shifting was chosen.
    ShiftReduce {
        /// The state where the conflict occurs.
        state: usize,
        /// The terminal in conflict.
        terminal: TerminalIndex,
        /// The production that would have been reduced.
        reduce_prod: ProductionIndex,
    },
    /// Reduce-reduce conflict; the earlier production was chosen.
    ReduceReduce {
        /// The state where the conflict occurs.
        state: usize,
        /// The terminal in conflict.
        terminal: TerminalIndex,
        /// The first conflicting production (the winner).
        prod1: ProductionIndex,
        /// The second conflicting production (the loser).
        prod2: ProductionIndex,
    },
}

/// The grammar for the LALR construction: the original productions plus an
/// internally augmented start production `S' -> S`.
struct LalrGrammar {
    /// Productions as (lhs, rhs); the last entry is the augmented one.
    productions: Vec<(NonTerminalIndex, Vec<Symbol>)>,
    /// Production indices per left-hand side, indexed by non-terminal
    /// (including the augmented `S'`).
    by_lhs: Vec<Vec<ProductionIndex>>,
    /// Index of the augmented production `S' -> S`.
    aug_prod: ProductionIndex,
    /// Number of terminals (for enumerating the symbol alphabet).
    num_terminals: usize,
}

impl LalrGrammar {
    /// Builds the augmented grammar for the given `Cfg`.
    fn new(cfg: &Cfg) -> Result<Self> {
        let aug_start = cfg.nonterminals.len() as NonTerminalIndex;
        let mut productions: Vec<(NonTerminalIndex, Vec<Symbol>)> =
            Vec::with_capacity(cfg.productions.len() + 1);
        for production in &cfg.productions {
            productions.push((production.lhs, production.rhs.clone()));
        }
        // The augmented production is the last one.
        let aug_prod = productions.len() as ProductionIndex;
        productions.push((aug_start, vec![Symbol::NonTerminal(cfg.start)]));

        let num_nonterminals = (aug_start + 1) as usize;
        let mut by_lhs = vec![Vec::new(); num_nonterminals];
        for (i, (lhs, _)) in productions.iter().enumerate() {
            by_lhs[*lhs as usize].push(i as ProductionIndex);
        }
        Ok(Self {
            productions,
            by_lhs,
            aug_prod,
            num_terminals: cfg.terminals.len(),
        })
    }

    /// The rhs of production `p`.
    fn rhs(&self, p: ProductionIndex) -> &[Symbol] {
        &self.productions[p as usize].1
    }

    /// All symbols of the alphabet: every terminal plus every non-terminal.
    fn all_symbols(&self) -> Vec<Symbol> {
        let mut symbols = Vec::with_capacity(self.num_terminals + self.by_lhs.len());
        for t in 0..self.num_terminals {
            symbols.push(Symbol::Terminal(t as TerminalIndex));
        }
        for n in 0..self.by_lhs.len() {
            symbols.push(Symbol::NonTerminal(n as NonTerminalIndex));
        }
        symbols
    }

    /// FIRST sets and nullability of all non-terminals (including `S'`).
    fn first_and_nullable(&self) -> Result<(Vec<BTreeSet<TerminalIndex>>, Vec<bool>)> {
        let n = self.by_lhs.len();
        let mut first = vec![BTreeSet::new(); n];
        let mut nullable = vec![false; n];
        loop {
            let mut changed = false;
            for (lhs, rhs) in self.productions.iter() {
                let lhs = *lhs as usize;
                if rhs.is_empty() {
                    if !nullable[lhs] {
                        nullable[lhs] = true;
                        changed = true;
                    }
                    continue;
                }
                let mut all_nullable = true;
                for symbol in rhs {
                    match symbol {
                        Symbol::Terminal(t) => {
                            if first[lhs].insert(*t) {
                                changed = true;
                            }
                            all_nullable = false;
                            break;
                        }
                        Symbol::NonTerminal(x) => {
                            // Copy first: `lhs` and `x` may alias (A -> A).
                            let added: Vec<TerminalIndex> =
                                first[*x as usize].iter().copied().collect();
                            let before = first[lhs].len();
                            first[lhs].extend(added);
                            if first[lhs].len() != before {
                                changed = true;
                            }
                            if !nullable[*x as usize] {
                                all_nullable = false;
                                break;
                            }
                        }
                        Symbol::Epsilon => {
                            bail!("epsilon symbol in production rhs; empty rhs denotes epsilon");
                        }
                    }
                }
                if all_nullable && !nullable[lhs] {
                    nullable[lhs] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        Ok((first, nullable))
    }

    /// FIRST of a symbol slice: the terminals and whether the whole slice is
    /// nullable.
    fn first_of_slice(
        &self,
        first: &[BTreeSet<TerminalIndex>],
        nullable: &[bool],
        symbols: &[Symbol],
    ) -> Result<(BTreeSet<TerminalIndex>, bool)> {
        let mut result = BTreeSet::new();
        let mut all_nullable = true;
        for symbol in symbols {
            match symbol {
                Symbol::Terminal(t) => {
                    result.insert(*t);
                    all_nullable = false;
                    break;
                }
                Symbol::NonTerminal(x) => {
                    result.extend(first[*x as usize].iter().copied());
                    if !nullable[*x as usize] {
                        all_nullable = false;
                        break;
                    }
                }
                Symbol::Epsilon => {
                    bail!("epsilon symbol in production rhs; empty rhs denotes epsilon");
                }
            }
        }
        Ok((result, all_nullable))
    }

    /// LR(0) closure of an item set.
    fn closure(&self, items: &BTreeSet<Item>) -> BTreeSet<Item> {
        let mut result = items.clone();
        let mut worklist: Vec<Item> = items.iter().copied().collect();
        while let Some(item) = worklist.pop() {
            let rhs = self.rhs(item.prod);
            if (item.pos as usize) < rhs.len() {
                if let Symbol::NonTerminal(x) = rhs[item.pos as usize] {
                    for &p in &self.by_lhs[x as usize] {
                        let new_item = Item { prod: p, pos: 0 };
                        if result.insert(new_item) {
                            worklist.push(new_item);
                        }
                    }
                }
            }
        }
        result
    }

    /// Goto of an item set on a symbol: the closure of the advanced items.
    fn goto(&self, items: &BTreeSet<Item>, symbol: Symbol) -> BTreeSet<Item> {
        let mut next = BTreeSet::new();
        for item in items {
            let rhs = self.rhs(item.prod);
            if (item.pos as usize) < rhs.len() && rhs[item.pos as usize] == symbol {
                next.insert(Item {
                    prod: item.prod,
                    pos: item.pos + 1,
                });
            }
        }
        if next.is_empty() {
            next
        } else {
            self.closure(&next)
        }
    }
}

/// The LR(0) automaton: full item sets and transitions.
struct Automaton {
    /// The full item set of each state.
    items: Vec<BTreeSet<Item>>,
    /// `transitions[state][symbol]` -> target state.
    transitions: Vec<BTreeMap<Symbol, usize>>,
}

/// Builds the LR(0) automaton by BFS over the goto function.
fn build_automaton(grammar: &LalrGrammar) -> Automaton {
    let mut automaton = Automaton {
        items: Vec::new(),
        transitions: Vec::new(),
    };
    let start_items = grammar.closure(&BTreeSet::from([Item {
        prod: grammar.aug_prod,
        pos: 0,
    }]));
    let mut index: BTreeMap<BTreeSet<Item>, usize> = BTreeMap::new();
    automaton.items.push(start_items.clone());
    automaton.transitions.push(BTreeMap::new());
    index.insert(start_items, 0);

    let symbols = grammar.all_symbols();
    let mut worklist = vec![0usize];
    while let Some(state) = worklist.pop() {
        let items = automaton.items[state].clone();
        for symbol in &symbols {
            let next = grammar.goto(&items, *symbol);
            if next.is_empty() {
                continue;
            }
            match index.get(&next) {
                Some(&target) => {
                    automaton.transitions[state].insert(*symbol, target);
                }
                None => {
                    let target = automaton.items.len();
                    automaton.items.push(next.clone());
                    automaton.transitions.push(BTreeMap::new());
                    automaton.transitions[state].insert(*symbol, target);
                    index.insert(next, target);
                    worklist.push(target);
                }
            }
        }
    }
    automaton
}

/// Lookahead terminal sets per state and item.
type LaMap = BTreeMap<Item, BTreeSet<TerminalIndex>>;

/// Computes the LALR(1) lookahead sets by fixed-point iteration.
///
/// Lookaheads propagate through the LR(1) closure within a state and
/// through the transitions between states, until no set changes anymore.
/// The result is the least fixed point of these rules, which is exactly
/// the LALR lookahead relation (LR(1) states merged by their LR(0) core).
fn compute_lookaheads(grammar: &LalrGrammar, automaton: &Automaton) -> Result<Vec<LaMap>> {
    let (first, nullable) = grammar.first_and_nullable()?;
    let n_states = automaton.items.len();

    // Seed: every item starts with an empty lookahead set; the augmented
    // start item sees the end of input.
    let mut la: Vec<LaMap> = automaton
        .items
        .iter()
        .map(|items| {
            items
                .iter()
                .map(|item| (*item, BTreeSet::new()))
                .collect::<LaMap>()
        })
        .collect();
    la[0]
        .entry(Item {
            prod: grammar.aug_prod,
            pos: 0,
        })
        .or_default()
        .insert(EOI);

    loop {
        let mut changed = false;

        // 1. Intra-state propagation (LR(1) closure): an item [A -> a.Xb]
        //    with lookaheads L gives [X -> .g] the lookaheads FIRST(b L).
        for state_la in la.iter_mut() {
            let snapshot: Vec<(Item, BTreeSet<TerminalIndex>)> = state_la
                .iter()
                .map(|(item, sets)| (*item, sets.clone()))
                .collect();
            for (item, lookaheads) in snapshot {
                if lookaheads.is_empty() {
                    continue;
                }
                let rhs = grammar.rhs(item.prod);
                let pos = item.pos as usize;
                if pos >= rhs.len() {
                    continue;
                }
                let Symbol::NonTerminal(x) = rhs[pos] else {
                    continue;
                };
                let (mut beta_first, all_nullable) =
                    grammar.first_of_slice(&first, &nullable, &rhs[pos + 1..])?;
                if all_nullable {
                    beta_first.extend(lookaheads.iter().copied());
                }
                for &b in &beta_first {
                    for &p in &grammar.by_lhs[x as usize] {
                        let entry = state_la.entry(Item { prod: p, pos: 0 }).or_default();
                        if entry.insert(b) {
                            changed = true;
                        }
                    }
                }
            }
        }

        // 2. Inter-state propagation: shifting a symbol keeps the
        //    lookahead of the parent item.
        for state in 0..n_states {
            let transitions: Vec<(Symbol, usize)> = automaton.transitions[state]
                .iter()
                .map(|(&symbol, &target)| (symbol, target))
                .collect();
            for (symbol, target) in transitions {
                let snapshot: Vec<(Item, BTreeSet<TerminalIndex>)> = la[state]
                    .iter()
                    .map(|(item, sets)| (*item, sets.clone()))
                    .collect();
                for (item, lookaheads) in snapshot {
                    let rhs = grammar.rhs(item.prod);
                    let pos = item.pos as usize;
                    if pos >= rhs.len() || rhs[pos] != symbol {
                        continue;
                    }
                    let entry = la[target]
                        .entry(Item {
                            prod: item.prod,
                            pos: item.pos + 1,
                        })
                        .or_default();
                    for &a in &lookaheads {
                        if entry.insert(a) {
                            changed = true;
                        }
                    }
                }
            }
        }

        if !changed {
            break;
        }
    }
    Ok(la)
}

/// Merges an action into the action map, applying the conflict resolution
/// policy of parol and recording resolved conflicts.
fn merge_action(
    actions: &mut BTreeMap<TerminalIndex, LRAction>,
    state: usize,
    terminal: TerminalIndex,
    action: LRAction,
    conflicts: &mut Vec<Conflict>,
) -> Result<()> {
    match actions.get(&terminal) {
        None => {
            actions.insert(terminal, action);
            Ok(())
        }
        Some(&existing) => {
            if existing == action {
                // The same action from two paths; nothing to do.
                return Ok(());
            }
            match (existing, action) {
                // Shift-reduce: shifting wins.
                (LRAction::Shift(_), LRAction::Reduce(prod)) => {
                    conflicts.push(Conflict::ShiftReduce {
                        state,
                        terminal,
                        reduce_prod: prod,
                    });
                    Ok(())
                }
                (LRAction::Reduce(old_prod), LRAction::Shift(_)) => {
                    conflicts.push(Conflict::ShiftReduce {
                        state,
                        terminal,
                        reduce_prod: old_prod,
                    });
                    actions.insert(terminal, action);
                    Ok(())
                }
                // Reduce-reduce: the earlier production wins.
                (LRAction::Reduce(old_prod), LRAction::Reduce(new_prod)) => {
                    let (winner, loser) = if old_prod <= new_prod {
                        (old_prod, new_prod)
                    } else {
                        (new_prod, old_prod)
                    };
                    conflicts.push(Conflict::ReduceReduce {
                        state,
                        terminal,
                        prod1: winner,
                        prod2: loser,
                    });
                    actions.insert(terminal, LRAction::Reduce(winner));
                    Ok(())
                }
                _ => bail!(
                    "internal error: conflicting LR actions ({existing:?} vs {action:?}) \
                     in state {state} on terminal {terminal}"
                ),
            }
        }
    }
}

/// Builds the parse table states from the item sets and lookahead sets.
fn build_table(
    grammar: &LalrGrammar,
    automaton: &Automaton,
    la: &[LaMap],
) -> Result<(LRParseTable, Vec<Conflict>)> {
    let mut conflicts = Vec::new();
    let mut states = Vec::with_capacity(automaton.items.len());

    for state_id in 0..automaton.items.len() {
        let mut actions: BTreeMap<TerminalIndex, LRAction> = BTreeMap::new();
        for (item, lookaheads) in &la[state_id] {
            let rhs = grammar.rhs(item.prod);
            let pos = item.pos as usize;
            if pos == rhs.len() {
                // Complete item: reduce, or accept for the augmented one.
                for &a in lookaheads {
                    if item.prod == grammar.aug_prod {
                        if a == EOI {
                            merge_action(
                                &mut actions,
                                state_id,
                                a,
                                LRAction::Accept,
                                &mut conflicts,
                            )?;
                        }
                        // Other lookaheads on the augmented item cannot
                        // occur in a valid augmented grammar.
                        continue;
                    }
                    merge_action(
                        &mut actions,
                        state_id,
                        a,
                        LRAction::Reduce(item.prod),
                        &mut conflicts,
                    )?;
                }
            } else if let Symbol::Terminal(t) = rhs[pos] {
                // Shift item: shift on terminal t. Shift actions are keyed
                // by the item's terminal and are unconditional — the item's
                // lookaheads only condition reduce actions. (Keying shifts
                // by lookaheads would produce spurious conflicts when two
                // shift items share a lookahead but not a terminal.)
                let target = automaton.transitions[state_id][&Symbol::Terminal(t)];
                merge_action(
                    &mut actions,
                    state_id,
                    t,
                    LRAction::Shift(target),
                    &mut conflicts,
                )?;
            }
        }

        // Goto entries: non-terminal transitions only.
        let mut gotos: Vec<(NonTerminalIndex, usize)> = automaton.transitions[state_id]
            .iter()
            .filter_map(|(&symbol, &target)| match symbol {
                Symbol::NonTerminal(x) => Some((x, target)),
                _ => None,
            })
            .collect();
        gotos.sort_by_key(|&(x, _)| x);

        states.push(LR1State {
            actions: actions.into_iter().collect(),
            gotos,
        });
    }
    Ok((LRParseTable { states }, conflicts))
}

/// Calculates the LALR(1) parse table for the given grammar.
///
/// Returns the table and the list of conflicts that were resolved during
/// construction (shift-reduce in favor of shifting, reduce-reduce in favor
/// of the earlier production — the policy of parol).
pub fn calculate_lalr1_parse_table(cfg: &Cfg) -> Result<(LRParseTable, Vec<Conflict>)> {
    let grammar = LalrGrammar::new(cfg)?;
    let automaton = build_automaton(&grammar);
    let la = compute_lookaheads(&grammar, &automaton)?;
    build_table(&grammar, &automaton, &la)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::par_parser::parse_grammar;

    // Terminal indices for the test grammars below: user terminals start at
    // FIRST_USER_TERMINAL = 5 in order of first appearance.
    const PLUS: TerminalIndex = 5;
    const STAR: TerminalIndex = 6;
    const LPAREN: TerminalIndex = 7;
    const RPAREN: TerminalIndex = 8;
    const ID: TerminalIndex = 9;

    fn cfg_of(input: &str) -> Cfg {
        let grammar = parse_grammar(input).expect("grammar should parse");
        build_cfg(&grammar).expect("cfg should build")
    }

    /// A minimal table-driven LR driver for the tests: checks whether the
    /// token sequence (without EOI) is accepted by the table.
    fn simulate(cfg: &Cfg, table: &LRParseTable, tokens: &[TerminalIndex]) -> bool {
        let mut input = tokens.to_vec();
        input.push(EOI);
        let mut states = vec![0usize];
        let mut pos = 0usize;
        loop {
            let state = *states.last().unwrap();
            let action = table.states[state]
                .actions
                .iter()
                .find(|(t, _)| *t == input[pos])
                .map(|(_, a)| *a);
            match action {
                Some(LRAction::Shift(next)) => {
                    states.push(next);
                    pos += 1;
                }
                Some(LRAction::Reduce(prod)) => {
                    let n = cfg.productions[prod as usize].rhs.len();
                    if n > states.len() - 1 {
                        return false;
                    }
                    states.truncate(states.len() - n);
                    let lhs = cfg.productions[prod as usize].lhs;
                    match table.states[*states.last().unwrap()]
                        .gotos
                        .iter()
                        .find(|(x, _)| *x == lhs)
                    {
                        Some((_, g)) => states.push(*g),
                        None => return false,
                    }
                }
                Some(LRAction::Accept) => return pos + 1 == input.len(),
                None => return false,
            }
        }
    }

    const EXPR_GRAMMAR: &str = r#"
%start S
%%
S: E;
E: E "+" T | T;
T: T "*" F | F;
F: "(" E ")" | "id";
"#;

    #[test]
    fn test_expr_grammar_no_conflicts() {
        let cfg = cfg_of(EXPR_GRAMMAR);
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert!(!table.states.is_empty());

        // Exactly one Accept action, on EOI.
        let accepts: Vec<usize> = table
            .states
            .iter()
            .enumerate()
            .filter(|(_, s)| s.actions.iter().any(|(_, a)| *a == LRAction::Accept))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(accepts.len(), 1, "{accepts:?}");
        let accept_state = &table.states[accepts[0]];
        assert!(accept_state
            .actions
            .iter()
            .any(|(t, a)| *t == EOI && *a == LRAction::Accept));

        // All indices are in range.
        for state in &table.states {
            for (_, a) in &state.actions {
                match a {
                    LRAction::Shift(g) => assert!(*g < table.states.len()),
                    LRAction::Reduce(p) => assert!(*p < cfg.productions.len() as ProductionIndex),
                    LRAction::Accept => {}
                }
            }
            for (_, g) in &state.gotos {
                assert!(*g < table.states.len());
            }
        }
    }

    #[test]
    fn test_expr_grammar_parses() {
        let cfg = cfg_of(EXPR_GRAMMAR);
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        assert!(conflicts.is_empty());
        // "id"
        assert!(simulate(&cfg, &table, &[ID]));
        // "id + id * id" (left recursion is handled natively by LR)
        assert!(simulate(&cfg, &table, &[ID, PLUS, ID, STAR, ID]));
        // "( id ) + id"
        assert!(simulate(&cfg, &table, &[LPAREN, ID, RPAREN, PLUS, ID]));
        // Trailing input is an error.
        assert!(!simulate(&cfg, &table, &[ID, ID]));
        // Missing operand is an error.
        assert!(!simulate(&cfg, &table, &[PLUS]));
        // Unclosed parenthesis is an error.
        assert!(!simulate(&cfg, &table, &[LPAREN, ID]));
    }

    const OPTIONAL_GRAMMAR: &str = r#"
%start S
%%
S: A "b";
A: [ "a" ];
"#;

    #[test]
    fn test_optional_epsilon_production() {
        // Terminals: "b" = 5, "a" = 6.
        let cfg = cfg_of(OPTIONAL_GRAMMAR);
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        assert!(conflicts.is_empty(), "{conflicts:?}");
        // "b" — the optional is empty (epsilon production).
        assert!(simulate(&cfg, &table, &[5]));
        // "a b" — the optional matches.
        assert!(simulate(&cfg, &table, &[6, 5]));
        // Trailing input is an error.
        assert!(!simulate(&cfg, &table, &[6, 5, 5]));
    }

    const AMBIGUOUS_GRAMMAR: &str = r#"
%start E
%%
E: E "+" E | "id";
"#;

    #[test]
    fn test_ambiguous_grammar_shift_reduce_conflict() {
        let cfg = cfg_of(AMBIGUOUS_GRAMMAR);
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        // The grammar is ambiguous. In LALR(1) the ambiguity shows up as a
        // shift-reduce conflict on "+" in the state after "E + E" (reduce
        // the inner E + E, or shift "+" for the outer one); shifting wins.
        assert!(
            conflicts
                .iter()
                .any(|c| matches!(c, Conflict::ShiftReduce { terminal: PLUS, .. })),
            "{conflicts:?}"
        );
        // Short inputs are still parsed (the resolution picks one path).
        // Terminals in this grammar: "+" = 5, "id" = 6.
        assert!(simulate(&cfg, &table, &[6]));
        assert!(simulate(&cfg, &table, &[6, 5, 6]));
    }

    #[test]
    fn test_reduce_reduce_conflict() {
        // Two complete items in the same state with overlapping lookaheads:
        // after "a", both A -> "a" and B -> "a" can reduce on EOI.
        let cfg = cfg_of(
            r#"
%start S
%%
S: A;
A: "a" | B;
B: "a";
"#,
        );
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        assert!(
            conflicts
                .iter()
                .any(|c| matches!(c, Conflict::ReduceReduce { .. })),
            "{conflicts:?}"
        );
        for conflict in &conflicts {
            if let Conflict::ReduceReduce { prod1, prod2, .. } = conflict {
                assert!(prod1 < prod2, "the earlier production must win");
            }
        }
        // The earlier production (A -> "a", index 1) wins, and the input
        // is still parsed: "a" reduces to A, then S -> A accepts.
        assert!(simulate(&cfg, &table, &[5]));
    }

    const DANGLING_ELSE_GRAMMAR: &str = r#"
%start S
%%
S: "if" E "then" S | "if" E "then" S "else" S | E;
E: "id";
"#;

    #[test]
    fn test_dangling_else_shift_reduce_conflict() {
        // Terminals: "if" = 5, "then" = 6, "else" = 7, "id" = 8.
        let cfg = cfg_of(DANGLING_ELSE_GRAMMAR);
        let (table, conflicts) = calculate_lalr1_parse_table(&cfg).unwrap();
        // The classic dangling-else grammar has a shift-reduce conflict on
        // "else", resolved in favor of shifting (nearest if wins).
        assert!(
            conflicts
                .iter()
                .any(|c| matches!(c, Conflict::ShiftReduce { terminal: 7, .. })),
            "{conflicts:?}"
        );
        // "if id then id else id" — the else binds to the inner if.
        assert!(simulate(&cfg, &table, &[5, 8, 6, 8, 7, 8]));
        // "if id then if id then id" — no else at all.
        assert!(simulate(&cfg, &table, &[5, 8, 6, 5, 8, 6, 8]));
        // A missing else-branch end is fine; stray input is not.
        assert!(!simulate(&cfg, &table, &[5, 8, 6, 8, 5, 8]));
    }
}
