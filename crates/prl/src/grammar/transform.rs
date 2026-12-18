//! Transformation from the `.par` AST into the internal [`Cfg`].
//!
//! The transformation follows parol's model:
//!
//! 1. **Non-terminal collection**: every production LHS is a non-terminal
//!    (start symbol first, then declaration order, then EBNF auxiliaries in
//!    creation order). There is NO separate terminal-declaration concept:
//!    `Plus: "\+"` is an ordinary non-terminal with a unit production to
//!    terminal `\+` (parol keeps it exactly this way in its Cfg).
//! 2. **Terminal collection**: reserved slots (EOI=0, NEW_LINE=1,
//!    WHITESPACE=2, LINE_COMMENT=3, BLOCK_COMMENT=4) followed by user
//!    terminals from index 5. Terminal identities are
//!    `(pattern, kind, lookahead)`; identical identities are deduplicated
//!    to a single terminal index (parol-compatible).
//! 3. **EBNF expansion** (parol-compatible model):
//!    - `( A | B )` with multiple alternatives → auxiliary `{Ctx}Group`
//!      with one production per alternative; single-alternative groups are
//!      inlined.
//!    - `[ X ]` → `{Ctx}Opt` with `Option<T>::Some` (body) and
//!      `Option<T>::None` (ε) productions; the reference carries
//!      `RefAttribute::Option`. A multi-alternative body (`[ A | B ]`) is
//!      lifted into an inner `{Ctx}Group` auxiliary so that the option has
//!      exactly one `OptionSome` production — parol's model keeps the whole
//!      alternation in a single `XOpt /* Option<T>::Some */: ( A | B );`
//!      production.
//!    - `{ X }` → `{Ctx}List` with `Vec<T>::Push` (body + self reference)
//!      and `Vec<T>::New` (ε) productions; the reference carries
//!      `RefAttribute::Vec`. A multi-alternative body (`{ A | B }`) is
//!      lifted the same way.
//!      Auxiliary names are context-based (`Ctx` = name of the production
//!      being expanded); the first occurrence has no suffix, later ones get
//!      `0`, `1`, ...
//! 4. **Terminal naming**: a non-terminal with exactly one production whose
//!    RHS is a single terminal ("primary non-terminal", parol-compatible)
//!    lends its name (and user type) to that terminal.
//! 5. **Scanner state resolution**: `%skip` and `%on` operands must name
//!    primary non-terminals (parol's `is_primary_non_terminal` rule); they
//!    resolve to the index of the single terminal in that production.
//!    State targets are validated.

use anyhow::{bail, Result};
use std::collections::HashMap;

use crate::par_parser::ast::{
    AstControl, Factor, Grammar, Literal, Lookahead, ScannerDirective, StateSwitchKind,
    Symbol as AstSymbol, TokenExpr,
};

use super::*;

/// Builds a [`Cfg`] from a parsed grammar.
pub fn build_cfg(grammar: &Grammar) -> Result<Cfg> {
    CfgBuilder::new(grammar).build()
}

/// Maps a literal kind to a [`TerminalKind`].
fn terminal_kind(literal: &Literal) -> TerminalKind {
    match literal {
        Literal::String(_) => TerminalKind::Legacy,
        Literal::Raw(_) => TerminalKind::Raw,
        Literal::Regex(_) => TerminalKind::Regex,
    }
}

/// Terminal identity for deduplication: (pattern, kind, lookahead).
/// parol's terminal index function keys terminals on exactly these parts.
type TerminalKey = (String, TerminalKind, Option<(bool, String, TerminalKind)>);

/// Counter state for auxiliary non-terminal naming.
#[derive(Default)]
struct AuxCounters {
    /// Names already used (to avoid collisions).
    used: HashMap<String, ()>,
    /// Counters per (context, suffix).
    counters: HashMap<(String, String), u32>,
}

impl AuxCounters {
    /// Creates the next auxiliary name for the given context and suffix.
    /// First occurrence has no suffix, later ones get `0`, `1`, ...
    fn next(&mut self, context: &str, suffix: &str) -> String {
        loop {
            let count = *self
                .counters
                .get(&(context.to_string(), suffix.to_string()))
                .unwrap_or(&0);
            // parol-style: first occurrence has no suffix, later ones get
            // `0`, `1`, ...
            let base = if count == 0 {
                format!("{context}{suffix}")
            } else {
                format!("{context}{suffix}{}", count - 1)
            };
            self.counters
                .entry((context.to_string(), suffix.to_string()))
                .and_modify(|c| *c += 1)
                .or_insert(1);
            if !self.used.contains_key(&base) {
                self.used.insert(base.clone(), ());
                return base;
            }
        }
    }
}

/// The incremental grammar builder.
struct CfgBuilder<'a> {
    grammar: &'a Grammar,
    cfg: Cfg,
    /// Terminal identity → terminal index, for deduplication.
    terminal_dedup: HashMap<TerminalKey, TerminalIndex>,
    /// Non-terminal name → non-terminal index.
    nt_indices: HashMap<String, NonTerminalIndex>,
    /// Scanner state name → index.
    state_indices: HashMap<String, usize>,
    /// Auxiliary non-terminal naming state.
    aux: AuxCounters,
}

impl<'a> CfgBuilder<'a> {
    fn new(grammar: &'a Grammar) -> Self {
        Self {
            grammar,
            cfg: Cfg::default(),
            terminal_dedup: HashMap::new(),
            nt_indices: HashMap::new(),
            state_indices: HashMap::new(),
            aux: AuxCounters::default(),
        }
    }

    fn build(mut self) -> Result<Cfg> {
        self.collect_scanner_states()?;
        self.collect_reserved_terminals();
        self.collect_nonterminals()?;
        self.expand_productions()?;
        self.name_terminals();
        self.resolve_scanner_state_refs()?;
        Ok(self.cfg)
    }

    // ------------------------------------------------------------------
    // Step 1: scanner states
    // ------------------------------------------------------------------

    fn collect_scanner_states(&mut self) -> Result<()> {
        // INITIAL is always index 0.
        self.cfg.scanner_states.push(ScannerState {
            name: "INITIAL".to_string(),
            ..Default::default()
        });
        self.state_indices.insert("INITIAL".to_string(), 0);

        for state in &self.grammar.scanner_states {
            if self.state_indices.contains_key(&state.name) {
                bail!("duplicate scanner state '{}'", state.name);
            }
            let idx = self.cfg.scanner_states.len();
            self.cfg.scanner_states.push(ScannerState {
                name: state.name.clone(),
                ..Default::default()
            });
            self.state_indices.insert(state.name.clone(), idx);
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Step 2: reserved terminals
    // ------------------------------------------------------------------

    fn collect_reserved_terminals(&mut self) {
        // The reserved terminal slots are FIXED (parol-compatible layout):
        // 0 = EOI, 1 = NEW_LINE, 2 = WHITESPACE, 3 = LINE_COMMENT,
        // 4 = BLOCK_COMMENT. Comment slots stay empty (no patterns) if the
        // grammar declares no comment directives; user terminals start at 5.
        self.cfg.terminals.push(Terminal {
            patterns: Vec::new(),
            kind: TerminalKind::Regex,
            role: TerminalRole::Eoi,
            name: "EndOfInput".to_string(),
            user_type: None,
            states: Vec::new(),
        });
        self.cfg.terminals.push(Terminal {
            patterns: vec![NEW_LINE_PATTERN.to_string()],
            kind: TerminalKind::Regex,
            role: TerminalRole::NewLine,
            name: "Newline".to_string(),
            user_type: None,
            states: Vec::new(),
        });
        self.cfg.terminals.push(Terminal {
            patterns: vec![WHITESPACE_PATTERN.to_string()],
            kind: TerminalKind::Regex,
            role: TerminalRole::Whitespace,
            name: "Whitespace".to_string(),
            user_type: None,
            states: Vec::new(),
        });
        self.cfg.terminals.push(Terminal {
            patterns: Vec::new(),
            kind: TerminalKind::Regex,
            role: TerminalRole::LineComment,
            name: "LineComment".to_string(),
            user_type: None,
            states: Vec::new(),
        });
        self.cfg.terminals.push(Terminal {
            patterns: Vec::new(),
            kind: TerminalKind::Regex,
            role: TerminalRole::BlockComment,
            name: "BlockComment".to_string(),
            user_type: None,
            states: Vec::new(),
        });

        // Scan directives for comment patterns and per-state flags.
        for dir in &self.grammar.directives {
            self.apply_directive_to_state(0, dir);
        }
        for state in &self.grammar.scanner_states {
            let idx = self.state_indices[&state.name];
            for dir in &state.directives {
                self.apply_directive_to_state(idx, dir);
            }
        }
    }

    /// Applies a scanner directive to the given state. Comment patterns
    /// fill the reserved slots 3 and 4.
    fn apply_directive_to_state(&mut self, state_idx: usize, dir: &ScannerDirective) {
        match dir {
            ScannerDirective::LineComment(lit) => {
                let t = &mut self.cfg.terminals[LINE_COMMENT as usize];
                t.patterns = vec![lit.pattern().to_string()];
                t.kind = terminal_kind(lit);
            }
            ScannerDirective::BlockComment(start, end) => {
                let t = &mut self.cfg.terminals[BLOCK_COMMENT as usize];
                // Grammars may declare several comment styles (Pascal has
                // both `(* *)` and `{ }`) — accumulate the pairs instead of
                // letting a later directive overwrite an earlier one. All
                // pairs share the kind of the first directive; mixing raw
                // and legacy-escaped comment literals is not supported.
                if t.patterns.is_empty() {
                    t.kind = terminal_kind(start);
                }
                t.patterns.push(start.pattern().to_string());
                t.patterns.push(end.pattern().to_string());
            }
            ScannerDirective::AutoNewlineOff => {
                self.cfg.scanner_states[state_idx].auto_newline_off = true;
            }
            ScannerDirective::AutoWsOff => {
                self.cfg.scanner_states[state_idx].auto_ws_off = true;
            }
            ScannerDirective::Skip(_)
            | ScannerDirective::On(_, _)
            | ScannerDirective::AllowUnmatched => {
                // Resolved in resolve_scanner_state_refs / build.
            }
        }
    }

    // ------------------------------------------------------------------
    // Step 3: non-terminals
    // ------------------------------------------------------------------

    fn collect_nonterminals(&mut self) -> Result<()> {
        // Start symbol first (index 0).
        self.cfg.start = self.intern_nonterminal(&self.grammar.start)?;

        // Then every production LHS in file order. Terminal declarations
        // (`Plus: "\+"`) are ordinary non-terminals with unit productions.
        for prod in &self.grammar.productions {
            self.intern_nonterminal(&prod.lhs)?;
        }
        Ok(())
    }

    fn intern_nonterminal(&mut self, name: &str) -> Result<NonTerminalIndex> {
        if let Some(&idx) = self.nt_indices.get(name) {
            return Ok(idx);
        }
        let idx = self.cfg.nonterminals.len() as NonTerminalIndex;
        self.cfg.nonterminals.push(NonTerminal {
            name: name.to_string(),
        });
        self.nt_indices.insert(name.to_string(), idx);
        self.aux.used.insert(name.to_string(), ());
        Ok(idx)
    }

    // ------------------------------------------------------------------
    // Step 5: EBNF expansion
    // ------------------------------------------------------------------

    fn expand_productions(&mut self) -> Result<()> {
        // Worklist of productions to expand: (LHS name, alternatives).
        // Auxiliaries are appended as they are created.
        let mut worklist: Vec<(String, Vec<crate::par_parser::ast::Alternation>)> = Vec::new();

        for prod in &self.grammar.productions {
            worklist.push((prod.lhs.clone(), prod.alternatives.clone()));
        }

        let mut i = 0;
        while i < worklist.len() {
            let (lhs, alternatives) = worklist[i].clone();
            i += 1;
            let lhs_idx = self.nt_indices[&lhs];
            for alt in alternatives {
                self.expand_alternation(&lhs, lhs_idx, alt)?;
            }
        }
        Ok(())
    }

    /// Expands one alternative into a production.
    fn expand_alternation(
        &mut self,
        context: &str,
        context_idx: NonTerminalIndex,
        alt: crate::par_parser::ast::Alternation,
    ) -> Result<()> {
        let mut rhs = Vec::new();
        let mut attributes = Vec::new();
        self.expand_factors(context, &mut rhs, &mut attributes, &alt)?;

        // Verify all referenced symbols are known.
        for symbol in &rhs {
            match symbol {
                Symbol::NonTerminal(idx) => {
                    if *idx as usize >= self.cfg.nonterminals.len() {
                        bail!("non-terminal index out of range");
                    }
                }
                Symbol::Terminal(idx) => {
                    if *idx as usize >= self.cfg.terminals.len() {
                        bail!("terminal index out of range");
                    }
                }
                Symbol::Epsilon => {}
            }
        }

        self.cfg.productions.push(Production {
            lhs: context_idx,
            rhs,
            attributes,
            attribute: None,
        });
        Ok(())
    }

    /// Expands a sequence of factors, appending to rhs/attributes.
    /// Nested groups/options/repeats create auxiliary productions via the
    /// worklist mechanism (returned through `pending_aux`).
    fn expand_factors(
        &mut self,
        context: &str,
        rhs: &mut Vec<Symbol>,
        attributes: &mut Vec<SymbolAttribute>,
        factors: &[Factor],
    ) -> Result<()> {
        for factor in factors {
            match factor {
                Factor::Symbol(sym) => {
                    self.expand_symbol(context, rhs, attributes, sym)?;
                }
                Factor::Group(alts) => {
                    if alts.len() == 1 {
                        // Single-alternative group: inline.
                        self.expand_factors(context, rhs, attributes, &alts[0])?;
                    } else {
                        let inner_idx = self.make_body_group(context, alts)?;
                        rhs.push(Symbol::NonTerminal(inner_idx));
                        attributes.push(SymbolAttribute::default());
                    }
                }
                Factor::Optional(alts) => {
                    validate_nonempty("optional", alts)?;
                    let aux_name = self.aux.next(context, "Opt");
                    let aux_idx = self.intern_nonterminal(&aux_name)?;
                    // Some production: the body. A multi-alternative body
                    // (`[ A | B ]`) is lifted into an inner group auxiliary so
                    // that this auxiliary keeps exactly one OptionSome
                    // production, as parol's model does (the whole alternation
                    // becomes a single `( A | B )` body).
                    let mut some_rhs = Vec::new();
                    let mut some_attrs = Vec::new();
                    if alts.len() > 1 {
                        let inner_idx = self.make_body_group(context, alts)?;
                        some_rhs.push(Symbol::NonTerminal(inner_idx));
                        some_attrs.push(SymbolAttribute::default());
                    } else {
                        self.expand_factors(context, &mut some_rhs, &mut some_attrs, &alts[0])?;
                    }
                    self.cfg.productions.push(Production {
                        lhs: aux_idx,
                        rhs: some_rhs,
                        attributes: some_attrs,
                        attribute: Some(ProdAttribute::OptionSome),
                    });
                    // None production: ε.
                    self.cfg.productions.push(Production {
                        lhs: aux_idx,
                        rhs: Vec::new(),
                        attributes: Vec::new(),
                        attribute: Some(ProdAttribute::OptionNone),
                    });
                    let attr = SymbolAttribute {
                        ref_attribute: Some(RefAttribute::Option),
                        ..Default::default()
                    };
                    rhs.push(Symbol::NonTerminal(aux_idx));
                    attributes.push(attr);
                }
                Factor::Repeat(alts) => {
                    validate_nonempty("repetition", alts)?;
                    let aux_name = self.aux.next(context, "List");
                    let aux_idx = self.intern_nonterminal(&aux_name)?;
                    // Push production: body + self reference. A multi-
                    // alternative body (`{ A | B }`) is lifted into an inner
                    // group auxiliary so that the list keeps exactly one
                    // VecPush production (parol's Case 2).
                    let mut push_rhs = Vec::new();
                    let mut push_attrs = Vec::new();
                    if alts.len() > 1 {
                        let inner_idx = self.make_body_group(context, alts)?;
                        push_rhs.push(Symbol::NonTerminal(inner_idx));
                        push_attrs.push(SymbolAttribute::default());
                    } else {
                        self.expand_factors(context, &mut push_rhs, &mut push_attrs, &alts[0])?;
                    }
                    push_rhs.push(Symbol::NonTerminal(aux_idx)); // self reference
                    push_attrs.push(SymbolAttribute::default());
                    self.cfg.productions.push(Production {
                        lhs: aux_idx,
                        rhs: push_rhs,
                        attributes: push_attrs,
                        attribute: Some(ProdAttribute::VecPush),
                    });
                    // New production: ε.
                    self.cfg.productions.push(Production {
                        lhs: aux_idx,
                        rhs: Vec::new(),
                        attributes: Vec::new(),
                        attribute: Some(ProdAttribute::VecNew),
                    });
                    let attr = SymbolAttribute {
                        ref_attribute: Some(RefAttribute::Vec),
                        ..Default::default()
                    };
                    rhs.push(Symbol::NonTerminal(aux_idx));
                    attributes.push(attr);
                }
            }
        }
        Ok(())
    }

    /// Expands a single symbol (terminal or non-terminal reference).
    fn expand_symbol(
        &mut self,
        _context: &str,
        rhs: &mut Vec<Symbol>,
        attributes: &mut Vec<SymbolAttribute>,
        sym: &AstSymbol,
    ) -> Result<()> {
        match sym {
            AstSymbol::Token(expr) => {
                let (symbol, attr) = self.terminal_to_symbol(expr)?;
                rhs.push(symbol);
                attributes.push(attr);
            }
            AstSymbol::TokenWithStates { states, expr } => {
                let (symbol, mut attr) = self.terminal_to_symbol(expr)?;
                // Resolve state names.
                let mut state_idxs = Vec::new();
                for name in states {
                    match self.state_indices.get(name) {
                        Some(&idx) => state_idxs.push(idx),
                        None => bail!("unknown scanner state '{name}'"),
                    }
                }
                if let Symbol::Terminal(t_idx) = symbol {
                    self.cfg.terminals[t_idx as usize].states = state_idxs;
                }
                let _ = &mut attr;
                rhs.push(symbol);
                attributes.push(attr);
            }
            AstSymbol::NonTerminal { name, control } => {
                // parol model: every identifier in an RHS is a non-terminal
                // reference; "terminal declarations" are unit productions.
                let nt_idx = self.intern_nonterminal(name)?;
                let mut attr = SymbolAttribute::default();
                attr.apply_control(control.as_ref());
                rhs.push(Symbol::NonTerminal(nt_idx));
                attributes.push(attr);
            }
        }
        Ok(())
    }

    /// Converts a terminal expression to a symbol + attribute, registering
    /// the terminal if needed.
    fn terminal_to_symbol(&mut self, expr: &TokenExpr) -> Result<(Symbol, SymbolAttribute)> {
        let pattern = expr.literal.pattern().to_string();
        let kind = terminal_kind(&expr.literal);
        // parol's terminal index function keys on (pattern, kind, lookahead).
        let la_key = expr.lookahead.as_ref().map(|la| {
            let la = lookahead_to_expr(la);
            (la.positive, la.pattern, la.kind)
        });
        let key = (pattern.clone(), kind, la_key);

        let index = match self.terminal_dedup.get(&key) {
            Some(&idx) => idx,
            None => {
                let idx = self.cfg.terminals.len() as TerminalIndex;
                self.cfg.terminals.push(Terminal {
                    patterns: vec![pattern],
                    kind,
                    role: TerminalRole::User,
                    name: String::new(), // anonymous terminal
                    user_type: None,
                    states: Vec::new(),
                });
                self.terminal_dedup.insert(key, idx);
                idx
            }
        };

        let mut attr = SymbolAttribute::default();
        if let Some(ctrl) = &expr.control {
            attr.apply_control(Some(ctrl));
        }
        if let Some(la) = &expr.lookahead {
            attr.lookahead = Some(lookahead_to_expr(la));
        }
        Ok((Symbol::Terminal(index), attr))
    }

    /// Pushes an auxiliary production for a group alternative.
    /// Creates an auxiliary non-terminal holding one plain production per
    /// alternative (an NtKind::Alt-style "group"), used for `( A | B )` groups
    /// and for lifting multi-alternative bodies of `[ A | B ]` / `{ A | B }`
    /// so that the surrounding Opt/List auxiliary keeps exactly two
    /// productions.
    fn make_body_group(
        &mut self,
        context: &str,
        alts: &[crate::par_parser::ast::Alternation],
    ) -> Result<NonTerminalIndex> {
        let aux_name = self.aux.next(context, "Group");
        let inner_idx = self.intern_nonterminal(&aux_name)?;
        for alt in alts {
            self.push_aux_production(inner_idx, None, alt.clone(), context)?;
        }
        Ok(inner_idx)
    }

    fn push_aux_production(
        &mut self,
        aux_idx: NonTerminalIndex,
        attribute: Option<ProdAttribute>,
        alt: crate::par_parser::ast::Alternation,
        context: &str,
    ) -> Result<()> {
        let mut body_rhs = Vec::new();
        let mut body_attrs = Vec::new();
        self.expand_factors(context, &mut body_rhs, &mut body_attrs, &alt)?;
        self.cfg.productions.push(Production {
            lhs: aux_idx,
            rhs: body_rhs,
            attributes: body_attrs,
            attribute,
        });
        Ok(())
    }

    // ------------------------------------------------------------------
    // Step 6: scanner state reference resolution
    // ------------------------------------------------------------------

    fn resolve_scanner_state_refs(&mut self) -> Result<()> {
        // Prolog directives belong to INITIAL (index 0).
        for dir in &self.grammar.directives {
            self.resolve_directive(0, dir)?;
        }
        for state in &self.grammar.scanner_states {
            let idx = self.state_indices[&state.name];
            for dir in &state.directives {
                self.resolve_directive(idx, dir)?;
            }
        }
        // allow_unmatched
        self.cfg.allow_unmatched = self
            .grammar
            .directives
            .iter()
            .any(|d| matches!(d, ScannerDirective::AllowUnmatched));

        // Type declarations.
        for (name, path) in &self.grammar.aliases.nt_types {
            self.cfg.nt_types.push((name.clone(), path.clone()));
        }
        self.cfg.t_type = self.grammar.aliases.t_type.clone();
        for (name, path) in &self.grammar.aliases.user_types {
            self.cfg.user_types.push((name.clone(), path.clone()));
        }
        Ok(())
    }

    /// Checks that a scanner state name is known.
    fn check_state_exists(&self, name: &str) -> Result<()> {
        if self.state_indices.contains_key(name) {
            Ok(())
        } else {
            bail!("unknown scanner state '{name}'");
        }
    }

    /// Resolves a `%skip` / `%on` operand to a terminal index.
    ///
    /// parol-compatible: the operand must be a "primary non-terminal" —
    /// a name with exactly one production whose RHS is a single terminal
    /// (parol's `is_primary_non_terminal` rule, see parol_grammar.rs).
    fn primary_terminal_index(&self, name: &str) -> Result<TerminalIndex> {
        let Some(&nt_idx) = self.nt_indices.get(name) else {
            bail!("'{name}' is not a terminal name (unknown non-terminal)");
        };
        let matching: Vec<&Production> = self
            .cfg
            .productions
            .iter()
            .filter(|p| p.lhs == nt_idx)
            .collect();
        if matching.len() != 1 {
            bail!(
                "'{name}' is not a primary non-terminal \
                 (expected exactly one production, found {})",
                matching.len()
            );
        }
        let prod = matching[0];
        if prod.rhs.len() != 1 {
            bail!("'{name}' is not a primary non-terminal (RHS is not a single terminal)");
        }
        match prod.rhs[0] {
            Symbol::Terminal(t_idx) => Ok(t_idx),
            _ => bail!("'{name}' is not a primary non-terminal (RHS is not a terminal)"),
        }
    }

    /// Names terminals after their declaring non-terminals.
    ///
    /// A non-terminal with exactly one production whose RHS is a single
    /// terminal is a "primary non-terminal"; the terminal gets the
    /// non-terminal's name. Later declarations win for the name (like
    /// parol's primary-non-terminal finder); the user type is taken from
    /// the first declaration that carries one.
    fn name_terminals(&mut self) {
        for nt in 0..self.cfg.nonterminals.len() {
            let nt_idx = nt as NonTerminalIndex;
            let matching: Vec<&Production> = self
                .cfg
                .productions
                .iter()
                .filter(|p| p.lhs == nt_idx)
                .collect();
            if matching.len() != 1 || matching[0].rhs.len() != 1 {
                continue;
            }
            if let Symbol::Terminal(t_idx) = matching[0].rhs[0] {
                let t = &mut self.cfg.terminals[t_idx as usize];
                t.name = self.cfg.nonterminals[nt_idx as usize].name.clone();
                if t.user_type.is_none() {
                    t.user_type = matching[0]
                        .attributes
                        .first()
                        .and_then(|a| a.user_type.clone());
                }
            }
        }
    }

    fn resolve_directive(&mut self, state_idx: usize, dir: &ScannerDirective) -> Result<()> {
        match dir {
            ScannerDirective::Skip(names) => {
                for name in names {
                    let t_idx = self.primary_terminal_index(name)?;
                    self.cfg.scanner_states[state_idx].skip.push(t_idx);
                }
            }
            ScannerDirective::On(triggers, switch) => {
                for trigger in triggers {
                    let t_idx = self.primary_terminal_index(trigger)?;
                    let action = match switch {
                        StateSwitchKind::Enter(target) => {
                            self.check_state_exists(target)?;
                            StateSwitchAction::Enter(target.clone())
                        }
                        StateSwitchKind::Push(target) => {
                            self.check_state_exists(target)?;
                            StateSwitchAction::Push(target.clone())
                        }
                        StateSwitchKind::Pop => StateSwitchAction::Pop,
                    };
                    self.cfg.scanner_states[state_idx]
                        .transitions
                        .push(StateTransition {
                            trigger: t_idx,
                            action,
                        });
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Converts an AST lookahead to a [`LookaheadExpr`].
fn lookahead_to_expr(la: &Lookahead) -> LookaheadExpr {
    match la {
        Lookahead::Positive(lit) => LookaheadExpr {
            positive: true,
            pattern: lit.pattern().to_string(),
            kind: terminal_kind(lit),
        },
        Lookahead::Negative(lit) => LookaheadExpr {
            positive: false,
            pattern: lit.pattern().to_string(),
            kind: terminal_kind(lit),
        },
    }
}

/// Validates that an EBNF construct is not empty.
fn validate_nonempty(what: &str, alts: &[crate::par_parser::ast::Alternation]) -> Result<()> {
    let all_empty = alts.iter().all(|alt| alt.is_empty());
    if alts.is_empty() || all_empty {
        bail!("empty {what}");
    }
    Ok(())
}

impl SymbolAttribute {
    /// Applies an AST control to this attribute.
    fn apply_control(&mut self, control: Option<&AstControl>) {
        if let Some(ctrl) = control {
            match ctrl {
                AstControl::Cut => self.cut = true,
                AstControl::MemberName(name) => self.member_name = Some(name.clone()),
                AstControl::UserType(ty) => self.user_type = Some(ty.clone()),
                AstControl::MemberWithUserType(name, ty) => {
                    self.member_name = Some(name.clone());
                    self.user_type = Some(ty.clone());
                }
            }
        }
    }
}
