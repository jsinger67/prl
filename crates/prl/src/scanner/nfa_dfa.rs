//! NFA construction, determinization and minimization for the scanner.
//!
//! Each terminal's regex AST is compiled into a Thompson NFA whose
//! transitions are labeled by character classes (from
//! [`ClassSet`](super::classes::ClassSet)) or by epsilon. All terminals of
//! one scanner state are merged into a single automaton; the subset
//! construction then yields the DFA and partition refinement minimizes it.

use anyhow::{bail, Result};
use std::collections::BTreeMap;

use super::classes::ClassSet;
use super::regex::complement_ranges;
use super::regex::RegexAst;

/// An NFA transition label: a character class or an epsilon move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// A character class id.
    Class(u32),
    /// An epsilon transition (no input consumed).
    Epsilon,
}

/// A labeled NFA edge from one state to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// The source state.
    pub from: u32,
    /// The edge label.
    pub label: Label,
    /// The target state.
    pub to: u32,
}

/// A Thompson NFA over character classes.
#[derive(Debug, Default)]
pub struct Nfa {
    /// All edges.
    pub edges: Vec<Edge>,
    /// Number of states.
    pub num_states: usize,
    /// The terminal each state accepts when reached after consuming a full
    /// token (None otherwise). Set by the terminal merging step.
    pub finals: Vec<Option<crate::grammar::TerminalIndex>>,
}

/// Sanity cap for `{m,n}` unrolling, to avoid explosions from huge counts.
const MAX_REPEAT_UNROLL: usize = 1000;

impl Nfa {
    /// Adds a new state and returns its index.
    pub fn new_state(&mut self) -> u32 {
        let idx = self.num_states as u32;
        self.num_states += 1;
        if self.finals.len() < self.num_states {
            self.finals.push(None);
        }
        idx
    }

    /// Adds an edge from `from` to `to`.
    pub fn add_edge(&mut self, from: u32, label: Label, to: u32) {
        self.edges.push(Edge { from, label, to });
    }

    /// Resolves a character range set into the class ids that cover it.
    fn classes_for_ranges(&self, class_set: &ClassSet, ranges: &[(char, char)]) -> Vec<u32> {
        // Ranges must be normalized (disjoint) for member_classes to be
        // exact; normalize defensively.
        let mut owned = ranges.to_vec();
        super::classes::normalize_ranges(&mut owned);
        class_set.member_classes(&owned)
    }

    /// Builds the NFA fragment for a regex AST and returns its (start, end)
    /// states. `end` is reached after consuming exactly the AST's language.
    pub fn build_fragment(&mut self, ast: &RegexAst, class_set: &ClassSet) -> Result<(u32, u32)> {
        match ast {
            RegexAst::CharSet(ranges) => {
                let (start, end) = (self.new_state(), self.new_state());
                for cls in self.classes_for_ranges(class_set, ranges) {
                    self.add_edge(start, Label::Class(cls), end);
                }
                Ok((start, end))
            }
            // The dot: any character except newline and carriage return.
            RegexAst::Dot => {
                let ranges = complement_ranges(&[('\n', '\n'), ('\r', '\r')]);
                self.build_fragment(&RegexAst::CharSet(ranges), class_set)
            }
            RegexAst::Concat(parts) => {
                if parts.is_empty() {
                    let s = self.new_state();
                    return Ok((s, s));
                }
                let (start, mut end) = self.build_fragment(&parts[0], class_set)?;
                for part in &parts[1..] {
                    let (next_s, next_e) = self.build_fragment(part, class_set)?;
                    self.add_edge(end, Label::Epsilon, next_s);
                    // Concat chains end at the last fragment's end.
                    end = next_e;
                }
                Ok((start, end))
            }
            RegexAst::Alt(parts) => {
                let (start, end) = (self.new_state(), self.new_state());
                for part in parts {
                    let (s, e) = self.build_fragment(part, class_set)?;
                    self.add_edge(start, Label::Epsilon, s);
                    self.add_edge(e, Label::Epsilon, end);
                }
                Ok((start, end))
            }
            RegexAst::Star(body) => {
                let (start, end) = (self.new_state(), self.new_state());
                let (s, e) = self.build_fragment(body, class_set)?;
                self.add_edge(start, Label::Epsilon, s); // enter the body
                self.add_edge(start, Label::Epsilon, end); // or skip it
                self.add_edge(e, Label::Epsilon, s); // loop
                self.add_edge(e, Label::Epsilon, end); // exit after a match
                Ok((start, end))
            }
            RegexAst::Plus(body) => {
                let (start, end) = (self.new_state(), self.new_state());
                let (s, e) = self.build_fragment(body, class_set)?;
                self.add_edge(start, Label::Epsilon, s);
                self.add_edge(e, Label::Epsilon, s); // loop
                self.add_edge(e, Label::Epsilon, end); // exit
                Ok((start, end))
            }
            RegexAst::Opt(body) => {
                let (start, end) = (self.new_state(), self.new_state());
                let (s, e) = self.build_fragment(body, class_set)?;
                self.add_edge(start, Label::Epsilon, s);
                self.add_edge(start, Label::Epsilon, end); // skip option
                self.add_edge(e, Label::Epsilon, end);
                Ok((start, end))
            }
            RegexAst::Repeat { min, max, body } => {
                let min_v = *min;
                let max_v = *max; // Option<usize>
                if let Some(max_v) = max_v {
                    // Bounded repetition: `min` mandatory copies followed by
                    // up to `max - min` optional ones.
                    if max_v < min_v {
                        bail!("regex repetition {{{min_v},{max_v}}} has max < min");
                    }
                    let extra = max_v - min_v;
                    if extra > MAX_REPEAT_UNROLL || min_v > MAX_REPEAT_UNROLL {
                        bail!("regex repetition {{{min_v},{max_v}}} is too large to unroll");
                    }
                    let (prefix_start, prefix_end) =
                        self.mandatory_chain(min_v, body, class_set)?;
                    Ok(if extra == 0 || min_v == 0 {
                        if min_v == 0 {
                            // Only optional copies: the prefix is a
                            // pass-through state.
                            let (opt_start, opt_end) =
                                self.optional_group(extra.max(min_v), body, class_set)?;
                            return Ok((opt_start, opt_end));
                        }
                        (prefix_start, prefix_end)
                    } else {
                        let (opt_start, opt_end) = self.optional_group(extra, body, class_set)?;
                        self.add_edge(prefix_end, Label::Epsilon, opt_start);
                        (prefix_start, opt_end)
                    })
                } else {
                    // Unbounded repetition `{m,}`.
                    if min_v == 0 {
                        // `{0,}` is plain zero-or-more.
                        return self.build_fragment(&RegexAst::Star((*body).clone()), class_set);
                    }
                    let (start, end) = self.mandatory_chain(min_v, body, class_set)?;
                    let (loop_s, loop_e) = self.build_fragment(body, class_set)?;
                    self.add_edge(end, Label::Epsilon, loop_s); // more copies
                    self.add_edge(loop_e, Label::Epsilon, loop_s); // loop
                    let out = self.new_state();
                    self.add_edge(loop_e, Label::Epsilon, out); // exit
                    Ok((start, out))
                }
            }
        }
    }

    /// Chains `count` copies of `body` end to end (mandatory repetitions).
    /// Returns the first copy's start and the last copy's end states; a
    /// count of zero yields a single pass-through state.
    fn mandatory_chain(
        &mut self,
        count: usize,
        body: &RegexAst,
        class_set: &ClassSet,
    ) -> Result<(u32, u32)> {
        if count == 0 {
            let s = self.new_state();
            return Ok((s, s));
        }
        let (first_s, mut end) = self.build_fragment(body, class_set)?;
        for _ in 1..count {
            let (s, e) = self.build_fragment(body, class_set)?;
            self.add_edge(end, Label::Epsilon, s);
            end = e;
        }
        Ok((first_s, end))
    }

    /// Builds a fragment matching zero or one occurrence of up to `count`
    /// chained copies of `body` (the optional tail of `{m,n}`).
    fn optional_group(
        &mut self,
        count: usize,
        body: &RegexAst,
        class_set: &ClassSet,
    ) -> Result<(u32, u32)> {
        let (start, end) = (self.new_state(), self.new_state());
        let mut prev_end: Option<u32> = None;
        for _ in 0..count {
            let (s, e) = self.build_fragment(body, class_set)?;
            match prev_end {
                Some(pe) => self.add_edge(pe, Label::Epsilon, s),
                None => self.add_edge(start, Label::Epsilon, s),
            }
            self.add_edge(e, Label::Epsilon, end);
            prev_end = Some(e);
        }
        Ok((start, end))
    }
}

/// A deterministic finite automaton over character classes.
#[derive(Debug, Clone)]
pub struct Dfa {
    /// Transitions per state and class (`None`: no transition).
    pub moves: Vec<Vec<Option<usize>>>,
    /// The terminal accepted in each state after consuming a complete
    /// token (ties resolved by the smallest terminal index).
    pub accepts: Vec<Option<crate::grammar::TerminalIndex>>,
}

/// Computes the epsilon closure of every NFA state as a sorted vector.
fn eps_closures(nfa: &Nfa) -> Vec<Vec<u32>> {
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nfa.num_states];
    for edge in &nfa.edges {
        if edge.label == Label::Epsilon {
            adj[edge.from as usize].push(edge.to);
        }
    }
    (0..nfa.num_states)
        .map(|state| {
            let mut visited = vec![false; nfa.num_states];
            let mut out: Vec<u32> = Vec::new();
            let mut queue: Vec<u32> = vec![state as u32];
            visited[state] = true;
            while let Some(q) = queue.pop() {
                out.push(q);
                for &target in &adj[q as usize] {
                    if !visited[target as usize] {
                        visited[target as usize] = true;
                        queue.push(target);
                    }
                }
            }
            out.sort();
            out.dedup();
            out
        })
        .collect()
}

/// Merges all terminal automata of one scanner state into a single NFA with
/// a shared start state. Each terminal's fragment end is marked accepting
/// for that terminal.
pub fn merge_terminals(
    terminals: &[(crate::grammar::TerminalIndex, RegexAst)],
    class_set: &ClassSet,
) -> Result<Nfa> {
    let mut nfa = Nfa::default();
    let start = nfa.new_state();
    for &(terminal_idx, ref ast) in terminals {
        let (s, e) = nfa.build_fragment(ast, class_set)?;
        nfa.add_edge(start, Label::Epsilon, s);
        nfa.finals[e as usize] = Some(terminal_idx);
    }
    Ok(nfa)
}

/// The accepted terminal of a DFA state: the smallest terminal index among
/// the accepting NFA states in its closure set (None if not accepting).
fn resolving_terminal(nfa: &Nfa, set: &[u32]) -> Option<crate::grammar::TerminalIndex> {
    set.iter()
        .filter_map(|&state| nfa.finals[state as usize])
        .min()
}

/// Subset construction: determinizes the merged NFA over `num_classes`
/// character classes. States are keyed by their sorted NFA state sets.
pub fn determinize(nfa: &Nfa, num_classes: u32) -> Dfa {
    determinize_core(nfa, num_classes, None)
}

/// Subset construction with an unconditional restart into `restart_state`:
/// every transition target contains the restart state even when no class
/// move exists. This is the string-search automaton ("KMP behavior"): it
/// survives any character and tracks a possible match start at every
/// position, which is what block-comment bodies need (the end pattern may
/// only be found after arbitrary comment text).
pub fn determinize_with_restart(nfa: &Nfa, num_classes: u32, restart_state: u32) -> Dfa {
    determinize_core(nfa, num_classes, Some(restart_state))
}

fn determinize_core(nfa: &Nfa, num_classes: u32, restart: Option<u32>) -> Dfa {
    let eps = eps_closures(nfa);
    let start_set: Vec<u32> = {
        let mut set = vec![0]; // the merged NFA's start state is 0
        extend_with_closure(&mut set, &eps);
        set.sort();
        set.dedup();
        set
    };

    // Transition lists per class for efficient subset construction.
    let mut by_class: Vec<Vec<(u32, u32)>> = vec![Vec::new(); num_classes as usize];
    for edge in &nfa.edges {
        if let Label::Class(c) = edge.label {
            by_class[c as usize].push((edge.from, edge.to));
        }
    }

    let mut states: Vec<Vec<u32>> = vec![start_set];
    let mut moves: Vec<Vec<Option<usize>>> = vec![vec![None; num_classes as usize]];
    let mut index_of: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
    index_of.insert(states[0].clone(), 0);

    let mut queue = vec![0usize];
    while let Some(state_idx) = queue.pop() {
        let set = states[state_idx].clone();
        for c in 0..num_classes {
            let mut raw: Vec<u32> = Vec::new();
            for &(from, to) in &by_class[c as usize] {
                if set.contains(&from) {
                    raw.push(to);
                }
            }
            let mut target: Vec<u32> = raw;
            // Apply the epsilon closure of all raw move targets.
            extend_with_closure(&mut target, &eps);
            if let Some(restart) = restart {
                // Unconditional restart: the match may begin at this very
                // position, so the start state is always included.
                target.push(restart);
                target.sort();
                target.dedup();
            }
            if target.is_empty() {
                continue; // no transition on this class
            }
            let target_idx = match index_of.get(&target) {
                Some(&idx) => idx,
                None => {
                    let idx = states.len();
                    states.push(target.clone());
                    moves.push(vec![None; num_classes as usize]);
                    index_of.insert(target, idx);
                    queue.push(idx);
                    idx
                }
            };
            moves[state_idx][c as usize] = Some(target_idx);
        }
    }

    // Resolve the accepted terminal per state.
    let accepts: Vec<Option<crate::grammar::TerminalIndex>> = states
        .iter()
        .map(|set| resolving_terminal(nfa, set))
        .collect();
    Dfa { moves, accepts }
}

/// Extends `target` with the epsilon closures of all its current members.
fn extend_with_closure(target: &mut Vec<u32>, eps: &[Vec<u32>]) {
    let base = target.clone();
    for p in base {
        for &q in &eps[p as usize] {
            target.push(q);
        }
    }
    target.sort();
    target.dedup();
}

/// Minimizes a DFA by partition refinement (Moore's algorithm): states are
/// grouped by their accepted terminal, then refined by transition
/// equivalence until the partition stops changing.
pub fn minimize(dfa: &Dfa) -> Dfa {
    let n = dfa.moves.len();
    if n == 0 {
        return dfa.clone();
    }

    // Initial partition: one group per accepted-terminal value. Group ids
    // stay dense (assigned in first-occurrence order).
    let mut partition: Vec<usize> = vec![0; n];
    let mut group_of: BTreeMap<Option<crate::grammar::TerminalIndex>, usize> = BTreeMap::new();
    for s in 0..n {
        if !group_of.contains_key(&dfa.accepts[s]) {
            group_of.insert(dfa.accepts[s], group_of.len());
        }
        partition[s] = group_of[&dfa.accepts[s]];
    }

    loop {
        // One refinement round: split groups by (current group, transition
        // image under the current partition). New ids stay dense.
        let mut signatures: BTreeMap<(usize, Vec<Option<usize>>), usize> = BTreeMap::new();
        let mut next_partition = vec![0; n];
        for s in 0..n {
            let signature = (
                partition[s],
                dfa.moves[s]
                    .iter()
                    .map(|m| m.map(|t| partition[t]))
                    .collect::<Vec<Option<usize>>>(),
            );
            if signatures.contains_key(&signature) {
                next_partition[s] = signatures[&signature];
            } else {
                let idx = signatures.len();
                signatures.insert(signature, idx);
                next_partition[s] = idx;
            }
        }
        if next_partition == partition {
            break; // stable: the DFA is minimal
        }
        partition = next_partition;
    }

    // The refined ids are dense, so each group's first member is its new
    // state; transitions map directly through the partition.
    let num_groups = partition.iter().max().map_or(0, |&g| g + 1);
    let mut representatives: Vec<Option<usize>> = vec![None; num_groups];
    for s in 0..n {
        if representatives[partition[s]].is_none() {
            representatives[partition[s]] = Some(s);
        }
    }
    Dfa {
        moves: (0..num_groups)
            .map(|g| {
                let rep = representatives[g].expect("every group has a representative");
                dfa.moves[rep]
                    .iter()
                    .map(|m| m.map(|t| partition[t]))
                    .collect()
            })
            .collect(),
        accepts: representatives
            .iter()
            .map(|&rep| dfa.accepts[rep.expect("every group has a representative")])
            .collect(),
    }
}

/// Sentinel transition target: no transition.
pub const DEAD_STATE: u32 = u32::MAX;
/// Sentinel accept value: the state accepts no terminal.
pub const NOT_ACCEPTING: i32 = -1;

/// A minimized DFA in the baked format consumed by `prl_runtime`.
#[derive(Debug, Clone)]
pub struct CompiledDfa {
    /// Number of character classes all transitions are keyed by.
    pub num_classes: u32,
    /// Flattened transition table: `transitions[state * num_classes + class]`
    /// holds the target state or [`DEAD_STATE`].
    pub transitions: Vec<u32>,
    /// The accepted terminal per state ([`NOT_ACCEPTING`] otherwise).
    pub accept: Vec<i32>,
}

impl CompiledDfa {
    /// Flattens a minimized DFA into the baked runtime format.
    pub fn from_dfa(dfa: &Dfa, num_classes: u32) -> Self {
        let states = dfa.moves.len();
        let mut transitions = vec![DEAD_STATE; states * num_classes as usize];
        for (state, row) in dfa.moves.iter().enumerate() {
            for (class, target) in row.iter().copied().enumerate() {
                if let Some(target) = target {
                    transitions[state * num_classes as usize + class] = target as u32;
                }
            }
        }
        let accept: Vec<i32> = dfa
            .accepts
            .iter()
            .map(|a| a.map_or(NOT_ACCEPTING, |t| t as i32))
            .collect();
        Self {
            num_classes,
            transitions,
            accept,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::TerminalIndex;
    use crate::scanner::classes::collect_base_sets;
    use crate::scanner::regex::parse_pattern;

    /// Compiles terminal patterns into a minimized compiled DFA and returns
    /// it together with the class set and the raw (unminimized) state count.
    fn compile(patterns: &[(TerminalIndex, &str)]) -> (CompiledDfa, ClassSet, usize) {
        let asts: Vec<(TerminalIndex, RegexAst)> = patterns
            .iter()
            .map(|&(t, p)| (t, parse_pattern(p).unwrap()))
            .collect();
        let base_sets: Vec<Vec<(char, char)>> = asts
            .iter()
            .flat_map(|(_, ast)| collect_base_sets(ast))
            .collect();
        let class_set = ClassSet::from_base_sets(&base_sets);
        let nfa = merge_terminals(&asts, &class_set).unwrap();
        let raw = determinize(&nfa, class_set.num_classes());
        let raw_count = raw.moves.len();
        let compiled = CompiledDfa::from_dfa(&minimize(&raw), class_set.num_classes());
        (compiled, class_set, raw_count)
    }

    /// The character class containing `c`.
    fn class_index(class_set: &ClassSet, c: char) -> u32 {
        class_set
            .classes
            .iter()
            .position(|cl| cl.contains(c))
            .expect("every char belongs to a class") as u32
    }

    /// Simulates the runtime longest-match scanning: returns the (terminal,
    /// length) pairs or an error when the input cannot be fully matched.
    fn tokenize(
        dfa: &CompiledDfa,
        class_set: &ClassSet,
        input: &str,
    ) -> Result<Vec<(TerminalIndex, usize)>> {
        let chars: Vec<char> = input.chars().collect();
        let mut tokens: Vec<(TerminalIndex, usize)> = vec![];
        let mut start = 0usize;
        while start < chars.len() {
            let mut state = 0usize;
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
                    last = Some((dfa.accept[state] as TerminalIndex, i - start));
                }
            }
            let (term, len) =
                last.ok_or_else(|| anyhow::anyhow!("no match at position {start}"))?;
            tokens.push((term, len));
            start += len;
        }
        Ok(tokens)
    }

    #[test]
    fn test_simple_alternation() {
        let (dfa, class_set, _) = compile(&[(5, "ab|cd")]);
        assert_eq!(
            tokenize(&dfa, &class_set, "abcd").unwrap(),
            vec![(5, 2), (5, 2)]
        );
    }

    #[test]
    fn test_longest_match_prefers_longer() {
        // "aab" matches terminal 5 ("aab") and the prefix "ab" of terminal 6;
        // the longest match wins.
        let (dfa, class_set, _) = compile(&[(5, "aab"), (6, "ab")]);
        assert_eq!(tokenize(&dfa, &class_set, "aab").unwrap(), vec![(5, 3)]);
    }

    #[test]
    fn test_minimization_reduces_states() {
        // {abc, abd}: the states reached after 'c' and 'd' are equivalent,
        // so minimization must produce fewer states than raw determinization.
        let (dfa, _, raw_count) = compile(&[(5, "abc|abd")]);
        let min_states = dfa.transitions.len() / dfa.num_classes as usize;
        assert!(
            min_states < raw_count,
            "minimization should reduce {raw_count} states to {min_states}"
        );
        // Both accepting terminals are still reachable.
        assert_eq!(
            dfa.accept.iter().filter(|&&a| a != NOT_ACCEPTING).count(),
            1,
            "{{abc,abd}} share one equivalent accept state"
        );
    }

    #[test]
    fn test_star_and_repetition() {
        let (dfa, class_set, _) = compile(&[(5, "x*")]);
        assert_eq!(tokenize(&dfa, &class_set, "xxx").unwrap(), vec![(5, 3)]);
        // Bounded repetition: a{2,3} on "aaa" matches all three.
        let (dfa, class_set, _) = compile(&[(5, "a{2,3}")]);
        assert_eq!(tokenize(&dfa, &class_set, "aaa").unwrap(), vec![(5, 3)]);
    }

    #[test]
    fn test_unmatched_input_fails() {
        let (dfa, class_set, _) = compile(&[(5, "ab")]);
        assert!(tokenize(&dfa, &class_set, "acb").is_err());
    }
}
