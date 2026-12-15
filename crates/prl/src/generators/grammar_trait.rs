//! Generation of the semantic-action grammar trait file.
//!
//! [`generate_grammar_trait_source`] emits the companion of the parser
//! source: one struct per non-terminal describing its right-hand side, an
//! `ASTType` enum over all node types, a user-facing `{Base}GrammarTrait<'t>`
//! with default no-op hook methods (one per regular non-terminal plus
//! `on_comment`), and an auto adapter `{Base}GrammarAuto<'t, 'u>` that
//! implements [`prl_runtime::ll_parser::UserActionsTrait`] — it accumulates
//! completed production nodes on an internal item stack, builds the typed
//! structs and forwards them to the user's trait implementation.
//!
//! Supported grammar shapes (v1):
//!
//! - every non-terminal with a **single** production becomes a struct;
//! - `{ X }` repetitions become list auxiliaries (`CtxList`) whose AST type
//!   is `Vec<Item>` — one iteration produces the item struct;
//! - `[ X ]` optionals become option auxiliaries (`CtxOpt`) of type
//!   `Option<Item>`.
//!
//! `%nt_type <NonTerminal> <Type>;` converts the single-terminal wrapper
//! productions of that non-terminal: the generated field has type `<Type>`
//! and is populated from the token text via `FromStr`.
//!
//! Non-terminals with several alternatives (e.g. `E: A | B;`) are not yet
//! supported and produce a clear generation error.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Result, bail};

use crate::grammar::{Cfg, NonTerminalIndex, ProdAttribute, Production, Symbol};
use super::synth_terminal_name;

/// Generate the grammar trait source (structs, `ASTType`, user trait and the
/// auto adapter) for `cfg`. `base_name` is the PascalCase base used for the
/// type names (`{base}GrammarTrait`, `{base}GrammarAuto`).
pub fn generate_grammar_trait_source(cfg: &Cfg, base_name: &str) -> Result<String> {
    let plan = analyze(cfg)?;

    let mut out = String::new();
    emit_header(&mut out, base_name);
    emit_imports(&mut out);
    emit_structs(&mut out, &plan);
    emit_ast_type(&mut out, &plan);
    emit_user_trait(&mut out, &plan, base_name);
    emit_adapter(&mut out, &plan, base_name);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Analysis
// ---------------------------------------------------------------------------

/// The AST shape of a non-terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NtKind {
    /// One production; nodes are pushed as-is.
    Regular,
    /// `{ X }` expansion (`VecPush` + `VecNew`); AST type is `Vec<Item>`.
    ListAux,
    /// `[ X ]` expansion (`OptionSome` + `OptionNone`); AST type is `Option<Item>`.
    OptAux,
}

/// Where a field's value comes from when a production completes.
#[derive(Debug, Clone, Copy)]
enum FieldSource {
    /// Pop an item of non-terminal `nt` from the adapter's stack.
    Pop(NonTerminalIndex),
    /// Clone terminal child `children[position]`.
    Token(usize),
    /// Parse terminal child `children[position].text` into the `%nt_type`
    /// user type.
    Convert(usize),
}

/// A planned struct field (shared by the struct and its productions).
#[derive(Debug, Clone)]
struct FieldPlan {
    name: String,
    ty: String,
    source: FieldSource,
    doc: String,
}

/// What a production does when it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProdAction {
    /// Regular non-terminal: build the struct, call the user hook, push it.
    Regular,
    /// List iteration (`{ X }` body + self-reference): append the item to
    /// the accumulated vector and push it back.
    ListPush,
    /// Empty case of a repetition: push an empty vector.
    ListNew,
    /// `[ X ]` body: push `Some(item)`.
    OptSome,
    /// `[ X ]` empty case: push `None`.
    OptNone,
}

/// A planned adapter method (one per production).
#[derive(Debug, Clone)]
struct ProdMethod {
    /// Method name on the adapter (unique in the file).
    method: String,
    doc_prod: String,
    nt_idx: NonTerminalIndex,
    action: ProdAction,
    fields: Vec<FieldPlan>,
}

/// A planned non-terminal entry.
#[derive(Debug, Clone)]
struct NtPlan {
    name: String,
    kind: NtKind,
    /// Snake-case hook name (regular non-terminals only; unique).
    hook: Option<String>,
    /// Adapter pop helper for this non-terminal's AST payload.
    pop_method: String,
    /// Payload type inside `ASTType` (e.g. `X<'t>`, `Vec<X<'t>>`).
    payload_ty: String,
    /// The struct fields, derived from the shape's primary production.
    fields: Vec<FieldPlan>,
}

/// Everything the emission needs.
struct GrammarPlan {
    nonterminals: Vec<NtPlan>,
    productions: Vec<ProdMethod>,
}

fn analyze(cfg: &Cfg) -> Result<GrammarPlan> {
    let conversions = conversion_map(cfg)?;

    // Group production indices per non-terminal (index order).
    let mut per_nt: Vec<Vec<usize>> = vec![Vec::new(); cfg.nonterminals.len()];
    for (pi, production) in cfg.productions.iter().enumerate() {
        per_nt[production.lhs as usize].push(pi);
    }

    let mut nonterminals: Vec<NtPlan> = Vec::with_capacity(cfg.nonterminals.len());
    for nt_idx in 0..cfg.nonterminals.len() {
        let name = cfg.nonterminals[nt_idx].name.clone();
        let prods = per_nt[nt_idx].clone();

        let kind = match prods.len() {
            1 => NtKind::Regular,
            2 => {
                let attrs = (
                    cfg.productions[prods[0]].attribute,
                    cfg.productions[prods[1]].attribute,
                );
                match attrs {
                    (Some(ProdAttribute::VecPush), Some(ProdAttribute::VecNew)) => NtKind::ListAux,
                    (Some(ProdAttribute::OptionSome), Some(ProdAttribute::OptionNone)) => {
                        NtKind::OptAux
                    }
                    // Two plain productions: a multi-alternative non-terminal.
                    (None, None) => bail!(
                        "non-terminal '{name}' has 2 alternatives; the grammar trait generator \
                         currently supports one production per non-terminal — split \
                         alternations into separate non-terminals or use {{ }} / [ ] groupings"
                    ),
                    _ => bail!(
                        "non-terminal '{name}' has two productions that do not form an EBNF \
                         repetition/optional expansion"
                    ),
                }
            }
            n => bail!(
                "non-terminal '{name}' has {n} alternatives; the grammar trait generator \
                 currently supports one production per non-terminal — split alternations into \
                 separate non-terminals or use {{ }} / [ ] groupings"
            ),
        };

        // %nt_type conversion check: only single-terminal regular wrappers.
        if let Some(user_ty) = conversions.get(&name).cloned() {
            let production = &cfg.productions[prods[0]];
            let convertible = kind == NtKind::Regular
                && production.rhs.len() == 1
                && matches!(production.rhs[0], Symbol::Terminal(_));
            if !convertible {
                bail!(
                    "%nt_type '{name}': conversion to `{user_ty}` is only supported for \
                     non-terminals whose production is a single terminal"
                );
            }
        }

        let fields = plan_fields(cfg, &cfg.productions[prods[0]], nt_idx as u16, true)?;

        let snake = unique_snake(&name, &nonterminals);
        let pop_method = format!("pop_{snake}");
        let hook = if kind == NtKind::Regular { Some(snake) } else { None };
        nonterminals.push(NtPlan {
            name: name.clone(),
            kind,
            hook,
            pop_method,
            payload_ty: match kind {
                NtKind::Regular => format!("{name}<'t>"),
                NtKind::ListAux => format!("Vec<{name}<'t>>"),
                NtKind::OptAux => format!("Option<{name}<'t>>"),
            },
            fields,
        });
    }

    // Adapter methods: one per production, in production order.
    let mut productions = Vec::with_capacity(cfg.productions.len());
    let mut method_names: Vec<String> = Vec::new();
    for (pi, production) in cfg.productions.iter().enumerate() {
        let nt_idx = production.lhs;
        let nt_plan = &nonterminals[nt_idx as usize];

        if production.rhs.iter().any(|s| matches!(s, Symbol::Epsilon)) {
            bail!(
                "epsilon symbol in the body of '{}' is not supported",
                nt_plan.name
            );
        }

        // Method name: snake case; auxiliary productions get _0/_1 by attribute.
        let base = match (nt_plan.kind, production.attribute) {
            (_, Some(ProdAttribute::VecPush)) | (_, Some(ProdAttribute::OptionSome)) => {
                format!("{}_0", snake_case(&nt_plan.name))
            }
            (_, Some(ProdAttribute::VecNew)) | (_, Some(ProdAttribute::OptionNone)) => {
                format!("{}_1", snake_case(&nt_plan.name))
            }
            (NtKind::Regular, None) => snake_case(&nt_plan.name),
            _ => unreachable!(),
        };
        let mut method = base.clone();
        if method_names.contains(&method) {
            let mut n = 2;
            while method_names.contains(&format!("{method}_{n}")) {
                n += 1;
            }
            method = format!("{method}_{n}");
        }
        method_names.push(method.clone());

        let action = match (nt_plan.kind, production.attribute) {
            (NtKind::Regular, None) => ProdAction::Regular,
            (_, Some(ProdAttribute::VecPush)) => ProdAction::ListPush,
            (_, Some(ProdAttribute::VecNew)) => ProdAction::ListNew,
            (_, Some(ProdAttribute::OptionSome)) => ProdAction::OptSome,
            (_, Some(ProdAttribute::OptionNone)) => ProdAction::OptNone,
            _ => unreachable!(),
        };

        productions.push(ProdMethod {
            method,
            doc_prod: render_production(cfg, pi as u32),
            nt_idx,
            action,
            // Production methods work on the full RHS; for list iterations
            // that includes the trailing self-reference (the accumulator).
            fields: plan_fields(cfg, production, nt_idx, false)?,
        });
    }

    Ok(GrammarPlan {
        nonterminals,
        productions,
    })
}

/// %nt_type conversions: non-terminal name → user type path.
fn conversion_map(cfg: &Cfg) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (name, ty) in &cfg.nt_types {
        if map.insert(name.clone(), ty.clone()).is_some() {
            bail!("duplicate %nt_type declaration for '{name}'");
        }
    }
    Ok(map)
}

/// Plan the struct fields of a production (in RHS order). For auxiliary
/// productions, `strip_trailing` drops the trailing self-reference (the
/// accumulated list/option), which is not part of the item's shape.
fn plan_fields(
    cfg: &Cfg,
    production: &Production,
    nt_idx: NonTerminalIndex,
    strip_trailing: bool,
) -> Result<Vec<FieldPlan>> {
    let conversions = conversion_map(cfg)?;
    let user_ty = conversions.get(&cfg.nonterminals[nt_idx as usize].name);

    // Drop the self-reference for list/option item shapes.
    let rhs_end = if strip_trailing
        && matches!(production.rhs.last(), Some(Symbol::NonTerminal(n)) if *n == nt_idx)
    {
        production.rhs.len() - 1
    } else {
        production.rhs.len()
    };

    let converting_single_terminal = rhs_end == 1
        && matches!(production.rhs[0], Symbol::Terminal(_))
        && user_ty.is_some()
        && production.attribute.is_none();

    let mut fields: Vec<FieldPlan> = Vec::new();
    for (pos, symbol) in production.rhs[..rhs_end].iter().enumerate() {
        let attr = production.attributes.get(pos);
        let member = attr.and_then(|a| a.member_name.as_deref());
        match symbol {
            Symbol::NonTerminal(nt) => {
                let child = &cfg.nonterminals[*nt as usize];
                let ty = payload_type(cfg, *nt);
                let name = field_name(member, &child.name, &fields)?;
                fields.push(FieldPlan {
                    name,
                    ty,
                    source: FieldSource::Pop(*nt),
                    doc: format!("Reference to non-terminal '{}'", child.name),
                });
            }
            Symbol::Terminal(t_idx) => {
                let terminal = &cfg.terminals[*t_idx as usize];
                let literal = if terminal.name.is_empty() {
                    terminal.patterns.join("|")
                } else {
                    terminal.name.clone()
                };
                let base = if !terminal.name.is_empty() {
                    terminal.name.clone()
                } else {
                    synth_terminal_name(&literal)
                };
                let name = field_name(member, &base, &fields)?;
                let (ty, source, doc) = if converting_single_terminal {
                    let ty = user_ty.cloned().unwrap_or_default();
                    (
                        ty.clone(),
                        FieldSource::Convert(pos),
                        format!("Terminal '{literal}' converted to `{ty}`"),
                    )
                } else {
                    ("Token<'t>".to_string(), FieldSource::Token(pos), format!("Terminal '{literal}'"))
                };
                fields.push(FieldPlan { name, ty, source, doc });
            }
            Symbol::Epsilon => unreachable!("epsilon symbols are rejected upfront"),
        }
    }
    Ok(fields)
}

/// The AST payload type for referencing non-terminal `nt_idx`.
fn payload_type(cfg: &Cfg, nt_idx: NonTerminalIndex) -> String {
    let name = &cfg.nonterminals[nt_idx as usize].name;
    let is_list = cfg.productions.iter().any(
        |p| p.lhs == nt_idx && p.attribute == Some(ProdAttribute::VecPush),
    );
    let is_opt = cfg.productions.iter().any(
        |p| p.lhs == nt_idx && p.attribute == Some(ProdAttribute::OptionSome),
    );
    match (is_list, is_opt) {
        (true, false) => format!("Vec<{name}<'t>>"),
        (false, true) => format!("Option<{name}<'t>>"),
        _ => format!("{name}<'t>"),
    }
}

/// A field name, unique within its production.
fn field_name(member: Option<&str>, base: &str, fields: &[FieldPlan]) -> Result<String> {
    let raw_base = match member {
        Some(m) => m,
        None => base,
    };
    let raw = snake_case(raw_base);
    if fields.iter().all(|f| f.name != raw) {
        return Ok(raw);
    }
    let mut n = 2;
    loop {
        let candidate = format!("{raw}_{n}");
        if fields.iter().all(|f| f.name != candidate) {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// `PlusOp` → `plus_op`; uniqueness against already-planned hooks.
/// `my_grammar` → `MyGrammar`.
pub fn pascal_case(text: &str) -> String {
    text.split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut first = true;
            w.chars()
                .map(|c| {
                    if first {
                        first = false;
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("")
}

fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 && !name.chars().nth(i - 1).unwrap_or('a').is_ascii_uppercase() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    let trimmed = out.trim_start_matches('_');
    if trimmed.is_empty() {
        "nt".to_string()
    } else {
        trimmed.to_string()
    }
}

fn unique_snake(name: &str, planned: &[NtPlan]) -> String {
    let raw = snake_case(name);
    if !planned.iter().any(|p| p.hook.as_deref() == Some(&raw)) {
        return raw;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{raw}_{n}");
        if !planned.iter().any(|p| p.hook.as_deref() == Some(&candidate)) {
            return candidate;
        }
        n += 1;
    }
}

/// Render a production as readable grammar text (for doc comments).
fn render_production(cfg: &Cfg, prod_idx: u32) -> String {
    let production = &cfg.productions[prod_idx as usize];
    let lhs = &cfg.nonterminals[production.lhs as usize].name;
    if production.rhs.is_empty() {
        return format!("{lhs}: ;");
    }
    let syms: Vec<String> = production
        .rhs
        .iter()
        .map(|s| match s {
            Symbol::Terminal(t) => {
                let terminal = &cfg.terminals[*t as usize];
                if terminal.name.is_empty() {
                    format!("\"{}\"", terminal.patterns.join("|"))
                } else {
                    terminal.name.clone()
                }
            }
            Symbol::NonTerminal(n) => cfg.nonterminals[*n as usize].name.clone(),
            Symbol::Epsilon => "<eps>".to_string(),
        })
        .collect();
    format!("{lhs}: {}", syms.join(" "))
}

// ---------------------------------------------------------------------------
// Emission
// ---------------------------------------------------------------------------

fn emit_header(out: &mut String, base_name: &str) {
    let _ = write!(
        out,
        "//! Generated by prl — do not edit.\n\
         //!\n\
         //! Semantic actions and derived AST types for the grammar\n\
         //! `{base_name}`. Implement [`{base_name}GrammarTrait`] where hooks are\n\
         //! needed and pass a [`{base_name}GrammarAuto`] wrapping it to the parser.\n\n\
         #![allow(dead_code, unused_imports)]\n\
         // Style lints do not apply to machine-generated code.\n\
         #![allow(clippy::all)]\n\n",
    );
}

fn emit_imports(out: &mut String) {
    out.push_str(
        "use std::marker::PhantomData;\n\n\
         use prl_runtime::errors::{ParserError, Result};\n\
         use prl_runtime::ll_parser::{ParseTreeType, ProductionIndex, UserActionsTrait};\n\
         use prl_runtime::token::Token;\n\n",
    );
}

fn emit_structs(out: &mut String, plan: &GrammarPlan) {
    out.push_str(
        "// ---------------------------------------------------------------------------\n\
         // Types derived from the structure of the grammar\n\
         // ---------------------------------------------------------------------------\n\n",
    );
    for nt in &plan.nonterminals {
        let _ = write!(
            out,
            "///\n/// Type derived for non-terminal '{}'\n///\n#[derive(Debug)]\npub struct {}<'t> {{\n",
            nt.name, nt.name
        );
        for field in &nt.fields {
            let _ = write!(
                out,
                "    /// {}\n    pub {}: {},\n",
                field.doc, field.name, field.ty
            );
        }
        // The phantom keeps the scanned-text lifetime alive even for structs
        // whose fields carry no `'t` (e.g. converted terminals).
        out.push_str(
            "    /// Holds the lifetime of the scanned text.\n    pub phantom: PhantomData<&'t str>,\n}\n\n",
        );
    }
}

fn emit_ast_type(out: &mut String, plan: &GrammarPlan) {
    out.push_str(
        "// ---------------------------------------------------------------------------\n\
         // Deduced AST type of the expanded grammar\n\
         // ---------------------------------------------------------------------------\n\n",
    );
    out.push_str("#[derive(Debug)]\npub enum ASTType<'t> {\n");
    for nt in &plan.nonterminals {
        let _ = writeln!(out, "    {}({}),", nt.name, nt.payload_ty);
    }
    out.push_str("}\n\n");
}

fn emit_user_trait(out: &mut String, plan: &GrammarPlan, base_name: &str) {
    let _ = write!(
        out,
        "// ---------------------------------------------------------------------------\n\
         // The user grammar trait — override the hooks you need\n\
         // ---------------------------------------------------------------------------\n\n\
         pub trait {base_name}GrammarTrait<'t> {{\n"
    );
    for nt in plan.nonterminals.iter().filter(|p| p.hook.is_some()) {
        let hook = nt.hook.as_ref().unwrap();
        let _ = write!(
            out,
            "    /// Semantic action for non-terminal '{}'\n\
             fn {}(&mut self, _arg: &{}<'t>) -> Result<()> {{\n        Ok(())\n    }}\n\n",
            nt.name, hook, nt.name
        );
    }
    out.push_str(
        "    /// Comment tokens (skipped by the parser); override to collect them.\n\
         fn on_comment(&mut self, _token: Token<'t>) {}\n}\n\n",
    );
}

fn emit_adapter(out: &mut String, plan: &GrammarPlan, base_name: &str) {
    let _ = write!(
        out,
        "// ---------------------------------------------------------------------------\n\
         // Auto adapter: builds the AST nodes and forwards them to the user grammar\n\
         // ---------------------------------------------------------------------------\n\n\
         pub struct {base_name}GrammarAuto<'t, 'u> {{\n\
             /// The user's grammar implementation.\n\
             user_grammar: &'u mut dyn {base_name}GrammarTrait<'t>,\n\
             /// Completed production nodes awaiting consumption by their parent.\n\
             item_stack: Vec<ASTType<'t>>,\n\
         }}\n\n\
         impl<'t, 'u> {base_name}GrammarAuto<'t, 'u> {{\n\
             /// Wrap a user grammar implementation.\n\
             pub fn new(user_grammar: &'u mut dyn {base_name}GrammarTrait<'t>) -> Self {{\n\
                 Self {{ user_grammar, item_stack: Vec::new() }}\n\
             }}\n\n"
    );

    // Pop helpers: one per non-terminal.
    for nt in &plan.nonterminals {
        let _ = write!(
            out,
            "    /// Pops a `{}` node from the item stack.\n\
             fn {}(&mut self) -> Result<{}> {{\n\
                 match self.item_stack.pop() {{\n\
                     Some(ASTType::{}(value)) => Ok(value),\n\
                     _ => Err(ParserError::DataError(\n\
                         format!(\"item stack: expected a '{}' node\")\n\
                     )),\n\
                 }}\n\
             }}\n\n",
            nt.name, nt.pop_method, nt.payload_ty, nt.name, nt.name
        );
    }

    // Token extraction helper. (Plain string: single braces are emitted
    // literally into the generated code.)
    out.push_str(
        "    /// Extracts terminal child `index` as a token.\n\
         fn token_at<'x>(children: &[ParseTreeType<'x>], index: usize) -> Result<Token<'x>> {\n\
             match children.get(index) {\n\
                 Some(ParseTreeType::T(token)) => Ok(token.clone()),\n\
                 _ => Err(ParserError::DataError(format!(\n\
                     \"expected a terminal child at position {index}\"\n\
                 )))\n\
             }\n\
         }\n\n",
    );

    // Production methods.
    for prod in &plan.productions {
        emit_production_method(out, plan, prod);
    }
    out.push_str("}\n\n");

    // UserActionsTrait implementation with dispatch. (Plain string blocks
    // below use single braces — they are emitted literally.)
    let _ = writeln!(
        out,
        "impl<'t> UserActionsTrait<'t> for {base_name}GrammarAuto<'t, '_> {{"
    );
    out.push_str(
        "    fn call_semantic_action_for_production_number(\n\
             &mut self,\n\
             prod_num: ProductionIndex,\n\
             children: &[ParseTreeType<'t>],\n\
         ) -> Result<()> {\n\
             match prod_num {\n",
    );
    for (pi, prod) in plan.productions.iter().enumerate() {
        out.push_str(&format!("            {pi} => self.{}(children),\n", prod.method));
    }
    out.push_str("            _ => Err(ParserError::DataError(\n                format!(\"unhandled production number {prod_num}\")\n            )),\n        }\n    }\n\n");
    out.push_str(
        "    fn on_comment(&mut self, token: Token<'t>) {\n        self.user_grammar.on_comment(token)\n    }\n}\n",
    );
}

/// Emit one production method of the adapter.
fn emit_production_method(out: &mut String, plan: &GrammarPlan, prod: &ProdMethod) {
    let nt_name = &plan.nonterminals[prod.nt_idx as usize].name;

    // Value extraction statements in stack-pop order (reverse field order);
    // tokens/converts read directly from the children slice.
    let mut stmts: Vec<String> = Vec::new();
    for (pos, field) in prod.fields.iter().rev().enumerate() {
        let is_tail = pos == 0 && prod.action == ProdAction::ListPush;
        match field.source {
            FieldSource::Pop(nt_idx) => {
                let child_plan = &plan.nonterminals[nt_idx as usize];
                let mutability = if is_tail { "mut " } else { "" };
                stmts.push(format!(
                    "let {}{} = self.{}()?;",
                    mutability, field.name, child_plan.pop_method
                ));
            }
            FieldSource::Token(pos) => {
                stmts.push(format!("let {} = Self::token_at(children, {pos})?;", field.name));
            }
            FieldSource::Convert(pos) => {
                let token_local = format!("_{}_text", field.name);
                stmts.push(format!(
                    "let {token_local} = Self::token_at(children, {pos})?;"
                ));
                stmts.push(format!(
                    "let {}: {} = {token_local}.text.parse::<{}>().map_err(|e| ParserError::DataError(\n\
                         format!(\"terminal conversion for '{nt_name}' failed: {{e}}\")\n                    ))?;",
                    field.name, field.ty, field.ty
                ));
            }
        }
    }

    // Value construction and push.
    let names: Vec<&str> = prod.fields.iter().map(|f| f.name.as_str()).collect();
    match prod.action {
        ProdAction::Regular | ProdAction::OptSome => {
            let literal = if names.is_empty() {
                format!("{nt_name} {{ phantom: PhantomData }}")
            } else {
                format!("{nt_name} {{ {}, phantom: PhantomData }}", names.join(", "))
            };
            stmts.push(format!("let built = {literal};"));
            if prod.action == ProdAction::Regular {
                if let Some(hook) = plan.nonterminals[prod.nt_idx as usize].hook.as_ref() {
                    stmts.push(format!("self.user_grammar.{hook}(&built)?;"));
                }
                stmts.push(format!("self.item_stack.push(ASTType::{nt_name}(built));"));
            } else {
                stmts.push(format!(
                    "self.item_stack.push(ASTType::{nt_name}(Some(built)));"
                ));
            }
        }
        ProdAction::ListPush => {
            // The last field holds the accumulated vector (the self-reference).
            let tail = prod.fields.last().expect("list production has fields");
            let body: Vec<&str> = names[..names.len() - 1].to_vec();
            let item = if body.is_empty() {
                format!("{nt_name} {{ phantom: PhantomData }}")
            } else {
                format!(
                    "{nt_name} {{ {}, phantom: PhantomData }}",
                    body.join(", ")
                )
            };
            stmts.push(format!("let built_item = {item};"));
            stmts.push(format!("{}.push(built_item);", tail.name));
            stmts.push(format!(
                "self.item_stack.push(ASTType::{nt_name}({}));",
                tail.name
            ));
        }
        ProdAction::ListNew | ProdAction::OptNone => {
            let empty = if prod.action == ProdAction::ListNew {
                "Vec::new()"
            } else {
                "None"
            };
            stmts.push(format!("self.item_stack.push(ASTType::{nt_name}({empty}));"));
        }
    }

    // Signature: rename the children parameter when unused.
    let param = if stmts.iter().any(|s| s.contains("children")) {
        "children"
    } else {
        "_children"
    };
    let _ = write!(
        out,
        "    /// Semantic action for `{}`.\nfn {}(&mut self, {param}: &[ParseTreeType<'t>]) -> Result<()> {{",
        prod.doc_prod, prod.method
    );
    out.push('\n');

    for stmt in &stmts {
        let _ = writeln!(out, "        {stmt}");
    }
    out.push_str("        Ok(())\n    }\n\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::transform::build_cfg;
    use crate::par_parser::parse_grammar;

    fn cfg_of(input: &str) -> Cfg {
        let grammar = parse_grammar(input).expect("grammar should parse");
        build_cfg(&grammar).expect("cfg should build")
    }

    #[test]
    fn test_generates_core_sections() {
        let cfg = cfg_of("%start Calc\n%nt_type Number = i64\n%%\nCalc: Number;\nNumber: /[0-9]+/;\n");
        let source = generate_grammar_trait_source(&cfg, "Calc").unwrap();
        assert!(source.contains("pub struct Calc<'t>"));
        assert!(source.contains("pub enum ASTType<'t>"));
        assert!(source.contains("pub trait CalcGrammarTrait<'t>"));
        assert!(source.contains("for CalcGrammarAuto<'t"), "adapter impl missing");
        assert!(source.contains(".parse::<i64>()"), "%nt_type conversion missing");
        assert!(source.contains(": i64,"), "converted field type missing");
    }

    #[test]
    fn test_list_repetition_shape() {
        let cfg = cfg_of("%start S\n%%\nS: Num { Op Num }; Op: '+'; Num: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "S").unwrap();
        assert!(source.contains("Vec<SList<'t>>"), "list field missing");
        assert!(source.contains("SList(Vec<SList<'t>>)"), "list variant missing");
    }

    #[test]
    fn test_multi_alternative_rejected() {
        let cfg = cfg_of("%start E\n%%\nE: T '+' E | T;\nT: /[0-9]/;\n");
        let err = generate_grammar_trait_source(&cfg, "E").unwrap_err();
        assert!(err.to_string().contains("alternatives"), "{err}");
    }

    #[test]
    fn test_snake_case() {
        assert_eq!(snake_case("PlusOp"), "plus_op");
        assert_eq!(snake_case("CalcList"), "calc_list");
        assert_eq!(snake_case("S"), "s");
    }
}