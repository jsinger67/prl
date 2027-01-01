//! Generation of the semantic-action grammar trait file.
//!
//! [`generate_grammar_trait_source`] emits the companion of the parser
//! source: one struct per non-terminal describing its right-hand side, an
//! `ASTType` enum over all node types, a user-facing `{Base}GrammarTrait<'t>`
//! with default no-op hook methods (one per regular non-terminal plus
//! `on_comment`), and an auto adapter `{Base}GrammarAuto<'t, 'u>` that
//! implements `prl_runtime::ll_parser::UserActionsTrait` — it accumulates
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
//! Non-terminals with several plain alternatives (e.g. `E: A | B;`) become an
//! enum with one arm per alternative (parol-style): each arm holds the
//! alternative's node struct, and the semantic hook receives a reference to
//! the enum. Arm names are derived from the alternative's symbols (non-terminal
//! names plus named terminals); alternatives consisting only of anonymous
//! literals fall back to `<NonTerminal>Var<i>`.
//!
//! `%nt_type <Name> = <Type>` converts the single-terminal wrapper
//! productions of that non-terminal: the generated field has type `<Type>`
//! and is populated from the token text via `FromStr`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{bail, Result};

use super::synth_terminal_name;
use crate::grammar::{Cfg, NonTerminalIndex, ProdAttribute, Production, Symbol};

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
    /// Several plain alternatives (`E: A | B;`); the node is an enum with one
    /// arm per alternative (parol-style).
    Alt,
    /// `{ X }` expansion (`VecPush` + `VecNew`); AST type is `Vec<Item>`.
    ListAux,
    /// `[ X ]` expansion (`OptionSome` + `OptionNone`); AST type is `Option<Item>`.
    OptAux,
}

/// One alternative of an enum non-terminal: the parol-style variant name and
/// its inner node struct.
#[derive(Debug, Clone)]
struct AltSpec {
    /// Enum arm name (e.g. `Number`), unique within the enum.
    variant: String,
    /// Name of the alternative's node struct (`{NT}{variant}` when the
    /// content naming applies, e.g. `FactorNumber`).
    struct_name: String,
    /// Fields of the alternative's node struct.
    fields: Vec<FieldPlan>,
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
    /// The value is held behind a `Box<...>` — the reference lies on a type
    /// cycle and needs indirection for finite struct size.
    boxed: bool,
    /// Cut-marked (`^`): the symbol produces no AST member. Terminals are
    /// skipped entirely (their token child stays unread); non-terminals are
    /// popped from the stack and discarded so the remaining pops keep their
    /// alignment. The parse tree itself is unaffected — it stays lossless.
    discarded: bool,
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
    /// Enum arm this production builds (`Some` for enum non-terminals).
    variant: Option<String>,
    /// Inner node struct name; `None` means the plain `{NT}<'t>` struct.
    inner_struct: Option<String>,
}

/// A planned non-terminal entry.
#[derive(Debug, Clone)]
struct NtPlan {
    name: String,
    kind: NtKind,
    /// Snake-case hook name (regular and enum non-terminals; unique).
    hook: Option<String>,
    /// Adapter pop helper for this non-terminal's AST payload.
    pop_method: String,
    /// Payload type inside `ASTType` (e.g. `X<'t>`, `Vec<X<'t>>`).
    payload_ty: String,
    /// Per-alternative enum specs (only populated for `NtKind::Alt`).
    alt_specs: Vec<AltSpec>,
    /// The struct fields, derived from the shape's primary production.
    /// Empty for enum non-terminals (each alternative has its own).
    fields: Vec<FieldPlan>,
}

/// Everything the emission needs.
struct GrammarPlan {
    nonterminals: Vec<NtPlan>,
    productions: Vec<ProdMethod>,
}

fn analyze(cfg: &Cfg) -> Result<GrammarPlan> {
    let conversions = conversion_map(cfg)?;

    // Type cycles need Box indirection (see reference_cycles).
    let cycles = reference_cycles(cfg);

    // Group production indices per non-terminal (index order).
    let mut per_nt: Vec<Vec<usize>> = vec![Vec::new(); cfg.nonterminals.len()];
    for (pi, production) in cfg.productions.iter().enumerate() {
        per_nt[production.lhs as usize].push(pi);
    }

    // All type names emitted so far; enum node structs get a _n suffix on
    // collision.
    let mut type_names: Vec<String> = Vec::new();

    let mut nonterminals: Vec<NtPlan> = Vec::with_capacity(cfg.nonterminals.len());
    for nt_idx in 0..cfg.nonterminals.len() {
        let name = cfg.nonterminals[nt_idx].name.clone();
        let prods = per_nt[nt_idx].clone();

        let all_plain = prods
            .iter()
            .all(|&p| cfg.productions[p].attribute.is_none());
        let kind = if all_plain && prods.len() == 1 {
            NtKind::Regular
        } else if all_plain {
            NtKind::Alt
        } else {
            match (
                prods.len(),
                &cfg.productions[prods[0]].attribute,
                &cfg.productions[prods[1]].attribute,
            ) {
                (_, Some(ProdAttribute::VecPush), Some(ProdAttribute::VecNew)) => NtKind::ListAux,
                (_, Some(ProdAttribute::OptionSome), Some(ProdAttribute::OptionNone)) => {
                    NtKind::OptAux
                }
                _ => bail!(
                    "non-terminal '{name}' has {} productions that do not form a valid EBNF \
                     repetition/optional expansion",
                    prods.len()
                ),
            }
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

        let fields = plan_fields(
            cfg,
            &cfg.productions[prods[0]],
            nt_idx as u16,
            true,
            &cycles,
        )?;

        // Enum alternatives: one variant + node struct per alternative.
        let alt_specs = if kind == NtKind::Alt {
            build_alt_specs(cfg, nt_idx as u16, &prods, &mut type_names, &cycles)?
        } else {
            Vec::new()
        };

        let snake = unique_snake(&name, &nonterminals);
        // `#` may not appear inside a plain identifier, so the pop helper
        // drops the raw marker (`r#final` → `pop_final`).
        let pop_method = format!("pop_{}", unraw(&snake));
        // Hooks exist for regular and enum non-terminals; the hook receives
        // the node (plain struct or enum).
        let hook = matches!(kind, NtKind::Regular | NtKind::Alt).then_some(snake);
        type_names.push(name.clone());
        nonterminals.push(NtPlan {
            name: name.clone(),
            kind,
            hook,
            pop_method,
            payload_ty: match kind {
                NtKind::Regular | NtKind::Alt => format!("{name}<'t>"),
                NtKind::ListAux => format!("Vec<{name}<'t>>"),
                NtKind::OptAux => format!("Option<{name}<'t>>"),
            },
            alt_specs,
            fields: if kind == NtKind::Alt {
                Vec::new()
            } else {
                fields
            },
        });
    }

    // Adapter methods: one per production, in production order. For enum
    // non-terminals the alternative index drives the method name (`x_0`, ...).
    let mut alt_index_by_prod: Vec<Option<usize>> = vec![None; cfg.productions.len()];
    for nt_idx in 0..cfg.nonterminals.len() {
        if nonterminals[nt_idx].kind == NtKind::Alt {
            for (i, &p) in per_nt[nt_idx].iter().enumerate() {
                alt_index_by_prod[p] = Some(i);
            }
        }
    }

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

        // Method name: snake case; auxiliary productions get _0/_1 by
        // attribute, enum alternatives get _0.._n by alternative index.
        let base = match (nt_plan.kind, production.attribute) {
            (_, Some(ProdAttribute::VecPush)) | (_, Some(ProdAttribute::OptionSome)) => {
                format!("{}_0", snake_case(&nt_plan.name))
            }
            (_, Some(ProdAttribute::VecNew)) | (_, Some(ProdAttribute::OptionNone)) => {
                format!("{}_1", snake_case(&nt_plan.name))
            }
            (NtKind::Regular, None) => snake_case(&nt_plan.name),
            (NtKind::Alt, None) => {
                let i = alt_index_by_prod[pi].unwrap_or(0);
                format!("{}_{}", snake_case(&nt_plan.name), i)
            }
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
            (NtKind::Regular, None) | (NtKind::Alt, None) => ProdAction::Regular,
            (_, Some(ProdAttribute::VecPush)) => ProdAction::ListPush,
            (_, Some(ProdAttribute::VecNew)) => ProdAction::ListNew,
            (_, Some(ProdAttribute::OptionSome)) => ProdAction::OptSome,
            (_, Some(ProdAttribute::OptionNone)) => ProdAction::OptNone,
            _ => unreachable!(),
        };

        // Enum alternative: variant + inner node struct from the alt specs.
        let (variant, inner_struct) = match (nt_plan.kind, production.attribute) {
            (NtKind::Alt, None) => {
                let i = alt_index_by_prod[pi].unwrap_or(0);
                let spec = &nt_plan.alt_specs[i.min(nt_plan.alt_specs.len() - 1)];
                (Some(spec.variant.clone()), Some(spec.struct_name.clone()))
            }
            _ => (None, None),
        };

        productions.push(ProdMethod {
            method,
            doc_prod: render_production(cfg, pi as u32),
            nt_idx,
            action,
            // Production methods work on the full RHS; for list iterations
            // that includes the trailing self-reference (the accumulator).
            fields: plan_fields(cfg, production, nt_idx, false, &cycles)?,
            variant,
            inner_struct,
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

/// Non-terminal reference pairs `(owner, referenced)` that lie on a type
/// cycle. A grammar like JSON's (`Value` → `Object` → `Members` → `Item` →
/// `Value`) produces recursive AST types; without indirection those have
/// infinite size (E0072). Boxing exactly the cyclic edges breaks every cycle
/// while keeping acyclic references plain — unlike parol, which boxes every
/// non-terminal reference by default.
fn reference_cycles(cfg: &Cfg) -> BTreeSet<(NonTerminalIndex, NonTerminalIndex)> {
    // Forward adjacency: production LHS → referenced non-terminals (RHS scan;
    // EBNF group expansions appear as plain NT references after transformation).
    let adj: Vec<Vec<NonTerminalIndex>> = {
        let mut map: Vec<Vec<NonTerminalIndex>> = vec![Vec::new(); cfg.nonterminals.len()];
        for production in &cfg.productions {
            for symbol in &production.rhs {
                if let Symbol::NonTerminal(nt) = symbol {
                    map[production.lhs as usize].push(*nt);
                }
            }
        }
        map
    };

    /// Can `target` be reached from `start` (over ≥ 0 edges)?
    fn reaches(
        start: NonTerminalIndex,
        target: NonTerminalIndex,
        adj: &[Vec<NonTerminalIndex>],
    ) -> bool {
        let mut seen = vec![false; adj.len()];
        let mut queue = vec![start as usize];
        while let Some(x) = queue.pop() {
            if x as NonTerminalIndex == target {
                return true;
            }
            if seen[x] {
                continue;
            }
            seen[x] = true;
            for &y in &adj[x] {
                queue.push(y as usize);
            }
        }
        false
    }

    // An edge (x, y) needs boxing iff it closes a cycle, i.e. y can reach x.
    let mut boxed = BTreeSet::new();
    for (x, edges) in adj.iter().enumerate() {
        for &y in edges {
            if reaches(y, x as NonTerminalIndex, &adj) {
                boxed.insert((x as NonTerminalIndex, y));
            }
        }
    }
    boxed
}

/// Content-based variant name for an alternative: the non-terminal names and
/// named terminal names of its RHS, PascalCase-concatenated. Anonymous
/// literals contribute nothing; `None` if everything is anonymous (the caller
/// falls back to an indexed name).
fn alt_content_name(cfg: &Cfg, production: &Production) -> Option<String> {
    let mut parts = String::new();
    for symbol in &production.rhs {
        match symbol {
            Symbol::NonTerminal(nt_idx) => {
                let nt = &cfg.nonterminals[*nt_idx as usize];
                let _ = write!(parts, "{}", pascal_case(&nt.name));
            }
            Symbol::Terminal(t_idx) => {
                let terminal = &cfg.terminals[*t_idx as usize];
                if !terminal.name.is_empty() {
                    let _ = write!(parts, "{}", pascal_case(&terminal.name));
                }
            }
            Symbol::Epsilon => {}
        }
    }
    (parts.len() >= 2).then_some(parts)
}

/// Build the variant/node-struct specs of an enum non-terminal. Names are
/// deduplicated within the enum and against all previously planned type
/// names; a colliding node struct gets a `_n` suffix.
fn build_alt_specs(
    cfg: &Cfg,
    nt_idx: NonTerminalIndex,
    prods: &[usize],
    type_names: &mut Vec<String>,
    cycles: &BTreeSet<(NonTerminalIndex, NonTerminalIndex)>,
) -> Result<Vec<AltSpec>> {
    let name = &cfg.nonterminals[nt_idx as usize].name;
    let mut specs: Vec<AltSpec> = Vec::with_capacity(prods.len());
    for (i, &pi) in prods.iter().enumerate() {
        let production = &cfg.productions[pi];

        // Variant name: content-based where possible, indexed fallback for
        // alternatives consisting only of anonymous literals.
        let content = alt_content_name(cfg, production);
        let base_variant = match &content {
            Some(c) => c.clone(),
            None => format!("{name}Var{i}"),
        };

        // Inner node struct: `{NT}{variant}` when content naming applies,
        // otherwise the same as the variant (unique by construction).
        let base_struct = match &content {
            Some(_) => format!("{name}{base_variant}"),
            None => base_variant.clone(),
        };

        let mut variant = base_variant.clone();
        if specs.iter().any(|s| s.variant == variant) {
            let mut n = 2;
            while specs.iter().any(|s| s.variant == format!("{variant}_{n}")) {
                n += 1;
            }
            variant = format!("{variant}_{n}");
        }

        let mut struct_name = if content.is_some() {
            base_struct
        } else {
            variant.clone()
        };
        if type_names.contains(&struct_name) || specs.iter().any(|s| s.struct_name == struct_name) {
            let mut n = 2;
            while type_names.contains(&format!("{struct_name}_{n}")) {
                n += 1;
            }
            struct_name = format!("{struct_name}_{n}");
        }

        let fields = plan_fields(cfg, production, nt_idx, false, cycles)?;
        specs.push(AltSpec {
            variant,
            struct_name: struct_name.clone(),
            fields,
        });
        type_names.push(struct_name);
    }
    Ok(specs)
}

/// Plan the struct fields of a production (in RHS order). For auxiliary
/// productions, `strip_trailing` drops the trailing self-reference (the
/// accumulated list/option), which is not part of the item's shape.
/// Non-terminal references lying on a type cycle are held behind `Box`.
fn plan_fields(
    cfg: &Cfg,
    production: &Production,
    nt_idx: NonTerminalIndex,
    strip_trailing: bool,
    cycles: &BTreeSet<(NonTerminalIndex, NonTerminalIndex)>,
) -> Result<Vec<FieldPlan>> {
    let conversions = conversion_map(cfg)?;
    let user_ty = conversions.get(&cfg.nonterminals[nt_idx as usize].name);

    // Drop the self-reference for list/option item shapes.
    let tail_is_self = strip_trailing
        && !production.rhs.is_empty()
        && matches!(production.rhs.last(), Some(Symbol::NonTerminal(n)) if *n == nt_idx);
    let rhs_end = if tail_is_self {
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
        // Cut-marked symbols produce no AST member — except the trailing
        // self-reference of a list/option accumulation, which must stay
        // poppable (the method pops and pushes it back regardless).
        let tail_pos = pos == rhs_end - 1 && production.attribute.is_some();
        let discarded = attr.map(|a| a.cut).unwrap_or(false) && !(tail_is_self || tail_pos);
        match symbol {
            Symbol::NonTerminal(nt) => {
                let child = &cfg.nonterminals[*nt as usize];
                let cyclic = cycles.contains(&(nt_idx, *nt));
                let ty = payload_type(cfg, *nt);
                // `Vec<T>` is itself a heap allocation, so it already breaks
                // size recursion through that edge — wrapping it in another
                // `Box` would cost one redundant allocation per construction.
                let boxed = cyclic && !ty.starts_with("Vec<");
                let ty = if boxed { format!("Box<{ty}>") } else { ty };
                let name = field_name(member, &child.name, &fields)?;
                fields.push(FieldPlan {
                    name,
                    ty,
                    source: FieldSource::Pop(*nt),
                    doc: format!("Reference to non-terminal '{}'", child.name),
                    boxed,
                    discarded,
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
                    (
                        "Token<'t>".to_string(),
                        FieldSource::Token(pos),
                        format!("Terminal '{literal}'"),
                    )
                };
                fields.push(FieldPlan {
                    name,
                    ty,
                    source,
                    doc,
                    boxed: false,
                    discarded,
                });
            }
            Symbol::Epsilon => unreachable!("epsilon symbols are rejected upfront"),
        }
    }
    Ok(fields)
}

/// The AST payload type for referencing non-terminal `nt_idx`.
fn payload_type(cfg: &Cfg, nt_idx: NonTerminalIndex) -> String {
    let name = &cfg.nonterminals[nt_idx as usize].name;
    let is_list = cfg
        .productions
        .iter()
        .any(|p| p.lhs == nt_idx && p.attribute == Some(ProdAttribute::VecPush));
    let is_opt = cfg
        .productions
        .iter()
        .any(|p| p.lhs == nt_idx && p.attribute == Some(ProdAttribute::OptionSome));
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
    // Cut-marked fields are not emitted, so they do not occupy a name slot.
    if fields.iter().all(|f| f.discarded || f.name != raw) {
        return Ok(raw);
    }
    let mut n = 2;
    loop {
        let candidate = format!("{raw}_{n}");
        if fields.iter().all(|f| f.discarded || f.name != candidate) {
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

/// Rust keywords that cannot be used as bare identifiers; a generated name
/// colliding with one becomes a raw identifier (`r#type`) — the same escape
/// parol applies (fields, hooks and methods are all produced through
/// `snake_case`). Keeping the original spelling avoids inventing artificial
/// names like `t_final` that diverge from the grammar and confuse build
/// errors.
const RUST_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "if", "impl", "in",
    "let", "loop", "macro", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
    "struct", "super", "trait", "true", "try", "type", "unsafe", "use", "where", "while", "yield",
];

fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        // Insert a separator before a camel-case hump — unless the previous
        // character already separates words (`CHARACTER_STRING` must not
        // become `character__string`).
        if c.is_ascii_uppercase() && i > 0 {
            let prev = name.chars().nth(i - 1).unwrap_or('a');
            if !prev.is_ascii_uppercase() && prev != '_' {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    let trimmed = out.trim_start_matches('_');
    let result = if trimmed.is_empty() {
        "nt".to_string()
    } else {
        trimmed.to_string()
    };
    if RUST_KEYWORDS.contains(&result.as_str()) {
        // Raw identifier: the name stays recognizable as the grammar's own.
        format!("r#{result}")
    } else {
        result
    }
}

/// The raw-identifier-free form of a name (`r#final` → `final`), used where
/// a plain identifier is required (e.g. intermediate local variables whose
/// name must not contain `#`).
fn unraw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn unique_snake(name: &str, planned: &[NtPlan]) -> String {
    let raw = snake_case(name);
    if !planned.iter().any(|p| p.hook.as_deref() == Some(&raw)) {
        return raw;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{raw}_{n}");
        if !planned
            .iter()
            .any(|p| p.hook.as_deref() == Some(&candidate))
        {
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
         // Style lints do not apply to machine-generated code; `_2` suffixes\n\
         // disambiguate duplicate symbol-derived names (e.g. two `String`-like\n\
         // declarations).\n\
         #![allow(clippy::all, non_camel_case_types)]\n\n",
    );
}

fn emit_imports(out: &mut String) {
    out.push_str(
        "use std::marker::PhantomData;\n\n\
         use prl_runtime::errors::{ParserError, Result, SyntaxError};\n\
         use prl_runtime::ll_parser::{ParseTreeType, ProductionIndex, UserActionsTrait};\n\
         use prl_runtime::token::Token;\n\n",
    );
}

fn emit_struct(out: &mut String, type_name: &str, fields: &[FieldPlan]) {
    let _ = write!(
        out,
        "///\n/// Type derived for the grammar production\n///\n#[derive(Debug)]\npub struct {}<'t> {{\n",
        type_name
    );
    for field in fields {
        if field.discarded {
            continue; // cut-marked: no AST member (tree stays lossless)
        }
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

fn emit_structs(out: &mut String, plan: &GrammarPlan) {
    out.push_str(
        "// ---------------------------------------------------------------------------\n\
         // Types derived from the structure of the grammar\n\
         // ---------------------------------------------------------------------------\n\n",
    );
    for nt in &plan.nonterminals {
        match nt.kind {
            NtKind::Alt => {
                // One node struct per alternative, then the enum itself.
                for spec in &nt.alt_specs {
                    emit_struct(out, &spec.struct_name, &spec.fields);
                }
                let _ = write!(
                    out,
                    "///\n/// Type derived for non-terminal '{}'\n///\n#[derive(Debug)]\npub enum {}<'t> {{\n",
                    nt.name, nt.name
                );
                for spec in &nt.alt_specs {
                    let _ = writeln!(out, "    {}({}<'t>),", spec.variant, spec.struct_name);
                }
                out.push_str("}\n\n");
            }
            _ => emit_struct(out, &nt.name, &nt.fields),
        }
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
         fn on_comment(&mut self, _token: Token<'t>) {}\n\n\
         /// Syntax errors while error recovery is enabled (see the parser's\n\
         /// recovery toggle); override to collect them. The parser caps and\n\
         /// deduplicates what it reports.\n\
         fn on_syntax_error(&mut self, _error: SyntaxError) {}\n}\n\n",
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
        out.push_str(&format!(
            "            {pi} => self.{}(children),\n",
            prod.method
        ));
    }
    out.push_str("            _ => Err(ParserError::DataError(\n                format!(\"unhandled production number {prod_num}\")\n            )),\n        }\n    }\n\n");
    out.push_str(
        "    fn on_comment(&mut self, token: Token<'t>) {\n        self.user_grammar.on_comment(token)\n    }\n\n\
         fn on_syntax_error(&mut self, error: SyntaxError) {\n        self.user_grammar.on_syntax_error(error)\n    }\n}\n",
    );
}

/// Emit one production method of the adapter.
fn emit_production_method(out: &mut String, plan: &GrammarPlan, prod: &ProdMethod) {
    let nt_name = &plan.nonterminals[prod.nt_idx as usize].name;

    // Value extraction statements in stack-pop order (reverse field order);
    // tokens/converts read directly from the children slice. Cut-marked
    // non-terminals are still popped — their stack entry must be discarded
    // so the remaining pops stay aligned; cut-marked terminals need no code
    // (their token child is simply never read).
    let mut stmts: Vec<String> = Vec::new();
    // List iterations keep cut-marked non-tail fields: their struct is emitted
    // with those fields (plan_fields strips the trailing self-reference, which
    // also protects the preceding symbols), so the adapter must fill them.
    // Discarding them here would make the generated trait fail to compile —
    // e.g. a `'|'` separator inside `{ '|'^ X }`.
    let is_list_push = prod.action == ProdAction::ListPush;
    for (pos, field) in prod.fields.iter().rev().enumerate() {
        let is_tail = pos == 0 && is_list_push;
        if field.discarded && !(is_list_push && !is_tail) {
            if let FieldSource::Pop(nt_idx) = field.source {
                let pop_method = &plan.nonterminals[nt_idx as usize].pop_method;
                stmts.push(format!("let _ = self.{pop_method}()?;"));
            }
            continue;
        }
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
                stmts.push(format!(
                    "let {} = Self::token_at(children, {pos})?;",
                    field.name
                ));
            }
            FieldSource::Convert(pos) => {
                // A local may not embed `#`, so the raw form is unescaped
                // here; only its *name* in the AST struct stays raw.
                let token_local = format!("_{}_text", unraw(&field.name));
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

    // Value construction and push. Boxed (cyclic) fields are wrapped in
    // Box::new; the popped values themselves stay unboxed on the stack.
    let field_expr = |f: &FieldPlan| -> String {
        if f.boxed {
            format!("{}: Box::new({})", f.name, f.name)
        } else {
            f.name.clone()
        }
    };
    // List iterations include cut-marked non-tail fields in the item, exactly
    // like their struct does (see emit_production_method above); every other
    // action skips discarded fields.
    let names: Vec<String> = prod
        .fields
        .iter()
        .filter(|f| !f.discarded || is_list_push)
        .map(&field_expr)
        .collect();
    match prod.action {
        ProdAction::Regular | ProdAction::OptSome => {
            let struct_ty = prod.inner_struct.as_deref().unwrap_or(nt_name);
            let literal = if names.is_empty() {
                format!("{struct_ty} {{ phantom: PhantomData }}")
            } else {
                format!(
                    "{struct_ty} {{ {}, phantom: PhantomData }}",
                    names.join(", ")
                )
            };
            stmts.push(format!("let built = {literal};"));

            // Enum non-terminals wrap the node into their arm before hooking.
            let value = match &prod.variant {
                Some(variant) => {
                    stmts.push(format!("let node = {}::{variant}(built);", nt_name));
                    "node".to_string()
                }
                None => "built".to_string(),
            };

            if prod.action == ProdAction::Regular {
                if let Some(hook) = plan.nonterminals[prod.nt_idx as usize].hook.as_ref() {
                    stmts.push(format!("self.user_grammar.{hook}(&{value})?;"));
                }
                stmts.push(format!(
                    "self.item_stack.push(ASTType::{nt_name}({value}));"
                ));
            } else {
                stmts.push(format!(
                    "self.item_stack.push(ASTType::{nt_name}(Some({value})));",
                ));
            }
        }
        ProdAction::ListPush => {
            // The last field holds the accumulated vector (the self-reference).
            let tail = prod.fields.last().expect("list production has fields");
            let body: Vec<String> = names[..names.len() - 1].to_vec();
            let item = if body.is_empty() {
                format!("{nt_name} {{ phantom: PhantomData }}")
            } else {
                format!("{nt_name} {{ {}, phantom: PhantomData }}", body.join(", "))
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
            stmts.push(format!(
                "self.item_stack.push(ASTType::{nt_name}({empty}));"
            ));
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
        let cfg =
            cfg_of("%start Calc\n%nt_type Number = i64\n%%\nCalc: Number;\nNumber: /[0-9]+/;\n");
        let source = generate_grammar_trait_source(&cfg, "Calc").unwrap();
        assert!(source.contains("pub struct Calc<'t>"));
        assert!(source.contains("pub enum ASTType<'t>"));
        assert!(source.contains("pub trait CalcGrammarTrait<'t>"));
        assert!(
            source.contains("for CalcGrammarAuto<'t"),
            "adapter impl missing"
        );
        assert!(
            source.contains(".parse::<i64>()"),
            "%nt_type conversion missing"
        );
        assert!(source.contains(": i64,"), "converted field type missing");
    }

    #[test]
    fn test_list_repetition_shape() {
        let cfg = cfg_of("%start S\n%%\nS: Num { Op Num }; Op: '+'; Num: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "S").unwrap();
        assert!(source.contains("Vec<SList<'t>>"), "list field missing");
        assert!(
            source.contains("SList(Vec<SList<'t>>)"),
            "list variant missing"
        );
    }

    #[test]
    fn test_multi_alternative_becomes_enum() {
        let cfg =
            cfg_of("%start E\n%%\nE: Term '+' E | Number;\nTerm: /[0-9]/; Number: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "E").unwrap();

        // Enum with one arm per alternative...
        assert!(source.contains("pub enum E<'t>"), "enum missing");
        assert!(
            source.contains("TermE(ETermE<'t>),"),
            "content variant missing"
        );
        assert!(source.contains("Number(ENumber<'t>),"), "variant missing");
        // ...each with its own node struct.
        assert!(
            source.contains("pub struct ETermE<'t>"),
            "node struct missing"
        );
        assert!(
            source.contains("pub struct ENumber<'t>"),
            "node struct missing"
        );
        // The hook receives the enum; alternatives get indexed methods.
        assert!(
            source.contains("fn e(&mut self, _arg: &E<'t>)"),
            "enum hook missing"
        );
        assert!(source.contains("fn e_0("), "alternative method missing");
        assert!(source.contains("fn e_1("), "alternative method missing");
        // The adapter wraps the node into the arm and pushes the enum.
        assert!(source.contains("let node = E::Number(built);"));
        assert!(source.contains("ASTType::E(node)"));
    }

    #[test]
    fn test_nt_type_on_enum_rejected() {
        let cfg = cfg_of("%start E\n%nt_type E = i64\n%%\nE: A | B;\nA: /[0-9]/; B: /[a-z]/;\n");
        let err = generate_grammar_trait_source(&cfg, "E").unwrap_err();
        assert!(err.to_string().contains("single terminal"), "{err}");
    }

    #[test]
    fn test_recursive_grammar_boxes_cycles() {
        // Value → Object → Members → Pair → Value is a type cycle; the
        // reference closing it must be held behind a Box (finite struct size).
        let cfg = cfg_of(
            "%start Value\n%%\nValue: Object | Number;\nObject: '{' Members '}';\nMembers: Pair { ','@comma Pair };\nPair: Str ':' Value;\nStr: /\"[^\"]*\"/; Number: /[0-9]+/;\n",
        );
        let source = generate_grammar_trait_source(&cfg, "V").unwrap();
        assert!(source.contains("Box<"), "cyclic reference not boxed");
    }

    #[test]
    fn test_acyclic_grammar_not_boxed() {
        // A strict chain (no reference cycles) needs no Box noise.
        let cfg = cfg_of("%start Expr\n%%\nExpr: Pair | Number;\nPair: Str ':' Number;\nStr: /\"[a-z]+\"/; Number: /[0-9]+/;\n");
        let source = generate_grammar_trait_source(&cfg, "Expr").unwrap();
        assert!(
            !source.contains("Box<"),
            "acyclic grammar got boxed: {source}"
        );
    }

    #[test]
    fn test_cut_terminal_has_no_field() {
        // `':'^` is cut: the colon produces no AST member; the string field
        // stays and keeps its position (the method reads children[0]).
        let cfg = cfg_of("%start P\n%%\nP: Str ':'^ V;\nStr: /\"[a-z]+\"/; V: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "P").unwrap();
        assert!(
            source.contains("pub str: Token<'t>"),
            "string field missing"
        );
        assert!(
            !source.contains("colon"),
            "cut terminal leaked a field: {source}"
        );
        // The remaining token child is still read at its original position.
        assert!(source.contains("Self::token_at(children, 0)"));
    }

    #[test]
    fn test_cut_nonterminal_is_popped_and_discarded() {
        // `Wrapper^` has no AST member, but the adapter must still pop its
        // stack entry so remaining pops stay aligned.
        let cfg = cfg_of("%start Root\n%%\nRoot: Wrapper^ ;\nWrapper: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "Root").unwrap();
        assert!(
            source.contains("let _ = self.pop_wrapper()?;"),
            "discard pop missing"
        );
        // The Root struct is empty apart from the phantom.
        let struct_block = source
            .split("pub struct Root<'t> {")
            .nth(1)
            .and_then(|b| b.split('}').next())
            .expect("Root struct not found");
        assert!(
            !struct_block.contains("wrapper"),
            "cut nonterminal leaked a field: {struct_block}"
        );
    }

    #[test]
    fn test_cut_list_item_is_kept_like_its_struct_field() {
        // List items keep cut-marked non-tail symbols: the item struct is
        // emitted with them (strip_trailing protects the shape), so the list
        // method must pop and fill them too. Discarding them here would make
        // the generated trait fail to compile — this is the shape of a `'^'`
        // separator inside `{ ','^ Item }`.
        let cfg = cfg_of("%start S\n%%\nS: Item { ','@comma Item^ }; Item: /[0-9]/;\n");
        let source = generate_grammar_trait_source(&cfg, "S").unwrap();
        assert!(
            source.contains("let item = self.pop_item()?;"),
            "cut-marked list element not popped into a field"
        );
        assert!(
            !source.contains("let _ = self.pop_item()?;"),
            "stale discard pop for the cut-marked element"
        );
        assert!(
            source.contains("Vec<SList<'t>>"),
            "accumulator field missing"
        );
    }

    #[test]
    fn test_multi_alternative_optional_and_repetition_generate() {
        // Regression for `[ A | B ]` / `{ A | B }`: multi-alternative bodies
        // must be lifted into inner group non-terminals so the Opt/List
        // auxiliaries have exactly two productions each (otherwise trait
        // generation fails with "do not form a valid EBNF repetition/optional
        // expansion").
        let cfg = cfg_of(
            "%start S\n%%\nS: Id [ Fun | Str ] { Num | Op } ;\nId: /[a-z]/;\nFun: \"fun\";\nStr: \"str\";\nNum: /[0-9]/;\nOp: \"\\+\";\n",
        );
        let source = generate_grammar_trait_source(&cfg, "S").unwrap();

        // The optional field is an Option around a single struct...
        assert!(
            source.contains("pub sopt: Option<SOpt<'t>>"),
            "optional field missing"
        );
        // ...whose body is the lifted group: an enum with one variant per
        // alternative, each with its own node struct.
        assert!(source.contains("pub enum SGroup<'t>"), "group enum missing");
        assert!(source.contains("Fun(SGroupFun<'t>),"), "variant missing");
        assert!(source.contains("Str(SGroupStr<'t>),"), "variant missing");
        // The repetition lifts the same way.
        assert!(
            source.contains("pub slist: Vec<SList<'t>>"),
            "list field missing"
        );
        assert!(
            source.contains("pub enum SGroup0<'t>"),
            "repetition group enum missing"
        );
    }

    #[test]
    fn test_snake_case() {
        assert_eq!(snake_case("PlusOp"), "plus_op");
        assert_eq!(snake_case("CalcList"), "calc_list");
        assert_eq!(snake_case("S"), "s");
        // Names already containing underscores must not gain a second one:
        // `CHARACTER_STRING` is `character_string`, not `character__string`.
        assert_eq!(snake_case("CHARACTER_STRING"), "character_string");
        assert_eq!(snake_case("My_Type_Name"), "my_type_name");
        // Reserved keywords become raw identifiers (parol's escape).
        assert_eq!(snake_case("Final"), "r#final");
        assert_eq!(snake_case("type"), "r#type");
        assert_eq!(unraw("r#final"), "final");
        assert_eq!(unraw("plus_op"), "plus_op");
    }

    #[test]
    fn test_keyword_nt_names_are_raw_identifiers() {
        // A non-terminal named after a reserved keyword must not produce a
        // bare `final` identifier (field, hook or method).
        let cfg = cfg_of(
            "%start Wrapper\n%%\nWrapper: Final Semicolon ;\nFinal: \"end\";\nSemicolon: \";\";\n",
        );
        let source = generate_grammar_trait_source(&cfg, "W").unwrap();
        assert!(source.contains("r#final"), "raw hook missing");
        assert!(!source.contains("fn final("), "bare keyword method leaked");
        assert!(!source.contains("pub final:"), "bare keyword field leaked");
        // The adapter invokes the user hook through the raw name as well.
        assert!(
            source.contains("self.user_grammar.r#final("),
            "raw hook invocation missing"
        );
    }

    #[test]
    fn test_keyword_convert_local_is_unescaped() {
        // A %nt_type conversion on a keyword-named terminal must use a plain
        // local (`_final_text`, not `_r#final_text`) while the AST field
        // stays raw.
        let cfg = cfg_of(
            "%start W\n%nt_type Final = i64\n%%\nW: Final Semicolon ;\nFinal: \"end\";\nSemicolon: \";\";\n",
        );
        let source = generate_grammar_trait_source(&cfg, "W").unwrap();
        assert!(source.contains("let _final_text"), "convert local missing");
        // No raw marker may end up inside a plain identifier: pop helpers
        // (`pop_final`, not `pop_r#final`) and locals are unescaped.
        assert!(
            !source.contains("_r#"),
            "raw name leaked into an identifier"
        );
    }

    #[test]
    fn test_keyword_pop_helper_is_unescaped() {
        let cfg = cfg_of(
            "%start Wrapper\n%%\nWrapper: Final Semicolon ;\nFinal: \"end\";\nSemicolon: \";\";\n",
        );
        let source = generate_grammar_trait_source(&cfg, "W").unwrap();
        assert!(!source.contains("pop_r#"), "raw marker in pop helper");
        assert!(
            source.contains("fn pop_final("),
            "unescaped pop helper missing"
        );
    }
}
