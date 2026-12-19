//! `prl` — the command-line interface of the prl parser generator.
//!
//! With no subcommand it generates a parser from a `.par` grammar file:
//! a self-contained parser source (all grammar tables baked in, depends only
//! on `prl_runtime`) plus an optional semantic-action grammar trait. The
//! parser kind defaults to the grammar file's `%grammar_type` directive
//! (LL(k) if absent); `-g/--grammar-type <TYPE>` overrides it explicitly
//! (`LL(k)` or `LALR(1)`, in generation and check-only mode alike). Outputs
//! are formatted with rustfmt as part of generation.
//!
//! Without `-p <FILE>` nothing is generated: `prl -f <file>` then only
//! checks the grammar (syntax and transformation), which is the fast path
//! for iterating on a `.par` file before wiring up parser generation.
//!
//! `prl new` scaffolds a complete crate — grammar, `build.rs` regeneration
//! wiring and a working demo main/lib — so a user can start from nothing
//! with `cargo build`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};

/// Periodic stderr heartbeat for potentially slow analysis phases.
///
/// A spawned thread wakes every `step` and, once the guarded phase has run
/// longer than `interval`, writes `message` to stderr — so fast runs stay
/// completely silent while long ones (large-grammar decidability analysis,
/// parse-table construction) visibly show they are still alive. Output goes
/// to stderr only, never polluting redirected stdout; dropping the guard
/// stops and joins the thread at its next tick.
struct Heartbeat {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn heartbeat(interval: Duration, message: &str) -> Heartbeat {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let message = message.to_string();
    let handle = std::thread::spawn(move || {
        let step = Duration::from_millis(100);
        let started = Instant::now();
        let mut next_report = interval;
        loop {
            if thread_stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(step);
            if started.elapsed() >= next_report {
                eprintln!("{message}");
                next_report += interval;
            }
        }
    });
    Heartbeat {
        stop,
        handle: Some(handle),
    }
}

/// Generate a parser (and optional trait) from a prl grammar file.
#[derive(Parser)]
#[command(version, about = "prl — an LL(k)/LALR(1) parser generator for Rust")]
struct Cli {
    /// Project subcommand; omit to generate a parser from the flags below.
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    generate: GenerateArgs,
}

#[derive(Subcommand)]
enum Command {
    /// Scaffold a new crate with a prl grammar and build.rs wiring.
    New(NewArgs),

    /// Print the FIRST(k) sets per production and per non-terminal.
    First(SetDumpArgs),

    /// Print the FOLLOW(k) sets per non-terminal.
    Follow(SetDumpArgs),

    /// Report the minimum lookahead each non-terminal needs (and whether the
    /// grammar is LL(k) at all).
    Decidable(LookaheadArgs),

    /// Show, in detail, the production pairs whose lookahead k-tuples overlap
    /// at the given k — the prl-specific companion to `decidable`.
    Conflicts(LookaheadArgs),

    /// Print the lookahead k-tuples of every production.
    CalculateKTuples(SetDumpArgs),

    /// Format a grammar file in normalized PAR form and print it.
    Format(FormatArgs),

    /// Report direct and indirect left-recursive non-terminals.
    LeftRecursions(GrammarFileArgs),

    /// Report non-productive non-terminals: those that cannot derive any
    /// terminal string (derivation cycles without a terminal escape).
    Productivity(GrammarFileArgs),

    /// Rewrite the grammar with left recursion removed (left-factored) and
    /// print or write the result in normalized PAR form.
    LeftFactor(LeftFactorArgs),
}

/// Flags of the default (generation) mode.
#[derive(Parser)]
struct GenerateArgs {
    /// Input grammar file (`.par`). Required in generation mode; the CLI
    /// also exposes `prl new` for scaffolding.
    #[arg(short, long)]
    file: Option<PathBuf>,

    /// Output parser source file. Without this option `prl -f <file>` only
    /// checks the grammar and generates nothing (no default output name).
    #[arg(short = 'p', long)]
    parser: Option<PathBuf>,

    /// Parser kind to generate — `LL(k)` or `LALR(1)` (case-insensitive;
    /// legacy spelling `LR(1)` accepted). Overrides the grammar file's
    /// `%grammar_type` directive; defaults to the directive's value, or LL(k)
    /// when absent. Applies to generation and check-only mode alike.
    #[arg(short = 'g', long = "grammar-type", value_name = "TYPE")]
    grammar_type: Option<String>,

    /// Write the semantic-action grammar trait (AST types, user hook trait
    /// and auto adapter) to this path.
    #[arg(short = 'a', long)]
    actions: Option<PathBuf>,

    /// Base name of the generated trait/adapter types (`{Base}GrammarTrait`,
    /// `{Base}GrammarAuto`). Defaults to the PascalCase grammar file stem.
    #[arg(short = 't', long)]
    trait_name: Option<String>,

    /// Maximum lookahead used during analysis (FIRST/FOLLOW k-tuples); LL(k)
    /// only. The baked-in parsers' token streams use the actual per-non-terminal
    /// limit, which never exceeds this value.
    #[arg(short = 'k', long, default_value_t = 5)]
    lookahead: usize,

    /// Write the expanded grammar (the transformed, EBNF-flattened one with
    /// `/* i */` index comments) to this file in PAR format. Parol's `-e`.
    /// Useful when referring to production indices that only exist in the
    /// expanded form.
    #[arg(short = 'e', long = "expanded")]
    expanded: Option<PathBuf>,

    /// Skip the final rustfmt pass over the generated files (they are
    /// formatted by default when the rustfmt binary is available).
    #[arg(long)]
    no_rustfmt: bool,

    /// Limit the production nesting depth enforced by the generated parser at
    /// runtime. Deeply nested inputs (e.g. long chains of parentheses) would
    /// otherwise recurse until the stack overflows; exceeding the limit yields
    /// a `MaxParsingDepthExceeded` parse error instead. Off by default —
    /// parol's equivalent is `--max-parsing-depth`.
    #[arg(long = "max-parsing-depth", value_name = "DEPTH")]
    max_parsing_depth: Option<usize>,
}

/// Flags of `prl new`.
#[derive(Parser)]
struct NewArgs {
    /// Directory where to create the new crate.
    #[arg(short, long)]
    path: PathBuf,

    /// The new crate is a binary executable (mutually exclusive with --lib).
    #[arg(short, long, required_unless_present_any = ["lib"])]
    bin: bool,

    /// The new crate is a library (mutually exclusive with --bin).
    #[arg(short, long, required_unless_present_any = ["bin"])]
    lib: bool,

    /// Name of the new crate; defaults to the directory name.
    #[arg(short, long)]
    name: Option<String>,

    /// Use this local prl checkout (path dependencies) instead of versioned
    /// crates.io dependencies in the generated project.
    #[arg(long = "prl-path")]
    prl_path: Option<PathBuf>,
}

/// Flags of the `first` / `follow` analysis commands (set dumps).
#[derive(Parser)]
struct SetDumpArgs {
    /// Input grammar file (`.par`).
    #[arg(short = 'f', long = "grammar-file")]
    grammar_file: PathBuf,

    /// Lookahead size k to dump (1..=10). Defaults to 1.
    #[arg(short = 'k', long = "lookahead", default_value_t = 1)]
    lookahead: usize,
}

/// Flags of the `decidable` / `conflicts` analysis commands (LL(k) checks).
#[derive(Parser)]
struct LookaheadArgs {
    /// Input grammar file (`.par`).
    #[arg(short = 'f', long = "grammar-file")]
    grammar_file: PathBuf,

    /// Maximum lookahead to check (1..=10). Defaults to 5.
    #[arg(short = 'k', long = "lookahead", default_value_t = 5)]
    lookahead: usize,
}

/// Flags of commands that only need a grammar file (`format`,
/// `left-recursions`).
#[derive(Parser)]
struct GrammarFileArgs {
    /// Input grammar file (`.par`).
    #[arg(short = 'f', long = "grammar-file")]
    grammar_file: PathBuf,
}

/// Flags of `format` (identical to [`GrammarFileArgs`], kept distinct for
/// future format options).
#[derive(Parser)]
struct FormatArgs {
    /// Input grammar file (`.par`).
    #[arg(short = 'f', long = "grammar-file")]
    grammar_file: PathBuf,
}

/// Flags of `left-factor`.
#[derive(Parser)]
struct LeftFactorArgs {
    /// Input grammar file (`.par`).
    #[arg(short = 'f', long = "grammar-file")]
    grammar_file: PathBuf,

    /// Write the factored grammar to this file instead of stdout.
    #[arg(short = 'o', long = "output-file")]
    output_file: Option<PathBuf>,
}

fn main() -> Result<()> {
    // Install the stderr logger; verbosity is controlled via RUST_LOG
    // (e.g. `RUST_LOG=prl=debug` or `RUST_LOG=trace`). Failures are ignored:
    // a second init (or RUST_LOG=off) must not break generation.
    let _ = env_logger::try_init();

    let now = Instant::now();

    let cli = Cli::parse();
    let result = match cli.command {
        Some(Command::New(args)) => new_project(&args),
        Some(Command::First(args)) => run_first_dump(&args),
        Some(Command::Follow(args)) => run_follow_dump(&args),
        Some(Command::Decidable(args)) => run_decidable(&args),
        Some(Command::Conflicts(args)) => run_conflicts(&args),
        Some(Command::CalculateKTuples(args)) => run_calculate_k_tuples(&args),
        Some(Command::Format(args)) => run_format(&args),
        Some(Command::LeftRecursions(args)) => run_left_recursions(&args),
        Some(Command::LeftFactor(args)) => run_left_factor(&args),
        Some(Command::Productivity(args)) => run_productivity(&args),
        None => run_generate(&cli.generate),
    };

    // Total runtime of the command, reported on stderr (as in the example
    // binaries) so it never ends up in redirected output of machine-readable
    // subcommands such as `format` or `left-factor`.
    if result.is_ok() {
        eprintln!("Elapsed time: {} ms", now.elapsed().as_millis());
    }
    result
}

// ---------------------------------------------------------------------------
// generation (default mode)
// ---------------------------------------------------------------------------

/// Human-readable grammar/parser type for CLI summaries, with the placeholder
/// `k` replaced by the maximum lookahead actually determined on LL(k)
/// grammars — the value generated parsers bake in as `LOOKAHEAD_K`. Shared by
/// the check-only and generation paths so both report the same thing.
fn grammar_type_name(kind: prl::generators::ParserKind, llk_k: Option<usize>) -> String {
    match kind {
        prl::generators::ParserKind::LALR => "LALR(1)".to_string(),
        prl::generators::ParserKind::LLK => match llk_k {
            Some(k) => format!("LL({k})"),
            None => "LL(k)".to_string(),
        },
    }
}

fn run_generate(args: &GenerateArgs) -> Result<()> {
    let grammar_file = args.file.as_ref().ok_or_else(|| {
        anyhow::anyhow!("--file <FILE> is required in generation mode (use `prl new` to scaffold)")
    })?;

    // `-g <TYPE>` overrides the grammar's own type declaration (directive or
    // default) for this run — in generation and check-only mode alike, so a
    // kind forced here is validated and generated exactly as reported.
    let kind_override = match args.grammar_type.as_deref() {
        Some(spec) => Some(prl::builder::parse_grammar_type(spec).ok_or_else(|| {
            anyhow::anyhow!(
                "unsupported grammar type '{spec}' for -g/--grammar-type; expected \
                 'LL(k)' or 'LALR(1)' (case-insensitive, legacy 'LR(1)' accepted)"
            )
        })?),
        None => None,
    };

    // Without `-p` there is no output target: only check the grammar (syntax
    // and transformation) instead of generating. Iterating on a `.par` file
    // then does not pay for parser generation, and no default-named file
    // appears in the working directory unnoticed.
    if args.parser.is_none() {
        let ignored = [
            ("--actions", args.actions.is_some()),
            ("--expanded", args.expanded.is_some()),
            ("--max-parsing-depth", args.max_parsing_depth.is_some()),
        ]
        .into_iter()
        .filter(|(_, given)| *given)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
        if !ignored.is_empty() {
            bail!(
                "cannot combine {} with grammar checking; pass -p <FILE> to generate a parser",
                ignored.join(", ")
            );
        }

        let (cfg, grammar) = prl::builder::obtain_cfg(grammar_file)
            .with_context(|| format!("grammar check failed for '{}'", grammar_file.display()))?;

        // Resolve the type exactly like generation does (`-g` override, then
        // directive, then LL(k) default), then validate that declaration the
        // way generation will: an LL(k) grammar gets the decidability
        // analysis, an LALR(1) grammar gets its parse table built. Both
        // surface problems right here instead of later at `-p` time.
        let (kind, from_directive) = prl::builder::resolve_kind(&grammar, kind_override)?;

        // Large grammars can keep the type-specific analysis busy for minutes
        // (FIRST/FOLLOW tuple sets alone take seconds per lookahead level);
        // without a sign of life that reads as a hang. The heartbeat prints to
        // stderr only after the threshold, so quick checks stay silent and
        // redirected output is never mixed with progress lines.
        let _heartbeat = heartbeat(
            Duration::from_secs(5),
            "Still checking grammar — large grammars can take a while (Ctrl+C aborts).",
        );

        // LALR(1): (table states, shift-reduce, reduce-reduce conflicts).
        let mut lalr_detail = None;
        let llk_k = match kind {
            prl::generators::ParserKind::LLK => {
                // An LALR(1) grammar has no LL decidability to check, and
                // forcing the analysis on it would spin through ever-growing
                // tuple sets until it looks hung. The analysis also surfaces
                // grammars that are not LL(k) at all right here.
                let mut sets = prl::analysis::SetCache::new(args.lookahead);
                // Maximum lookahead over all non-terminals — the same value
                // parsers bake in as `LOOKAHEAD_K`, clamped to at least 1.
                let k = prl::analysis::calculate_k(&cfg, args.lookahead, &mut sets)?;
                Some(k.max(1))
            }
            prl::generators::ParserKind::LALR => {
                // Conflicts are not fatal — generated parsers resolve them
                // with parol's policy and document them — but a construction
                // failure is real news, so report it now.
                let (table, conflicts) = prl::analysis::calculate_lalr1_parse_table(&cfg)
                    .context("LALR(1) parse table construction failed")?;
                let shift_reduce = conflicts
                    .iter()
                    .filter(|c| matches!(c, prl::analysis::Conflict::ShiftReduce { .. }))
                    .count();
                let reduce_reduce = conflicts.len() - shift_reduce;
                lalr_detail = Some((table.states.len(), shift_reduce, reduce_reduce));
                None
            }
        };

        let kind_name = grammar_type_name(kind, llk_k);
        let directive_note = if from_directive {
            " (per %grammar_type)"
        } else {
            ""
        };

        // The conflict total joins the summary inline for LALR(1) grammars —
        // the analogue of the determined k on LL(k).
        let conflict_info = match (kind, &lalr_detail) {
            (prl::generators::ParserKind::LALR, Some((_, sr, rr))) => {
                let total = *sr + *rr;
                if total == 0 {
                    ", no conflicts".to_string()
                } else {
                    format!(", {total} conflict{}", if total == 1 { "" } else { "s" })
                }
            }
            _ => String::new(),
        };

        println!(
            "Grammar '{}' checked successfully ({} productions, {kind_name} parser{directive_note}{conflict_info}). No parser generated; pass -p <FILE> to write one.",
            grammar_file.display(),
            cfg.productions.len(),
        );
        if let Some((states, sr, rr)) = lalr_detail {
            let breakdown = match (sr, rr) {
                (0, 0) => String::new(),
                _ => format!(" ({sr} shift-reduce / {rr} reduce-reduce resolved)"),
            };
            println!("LALR(1) parse table: {states} states{breakdown}.");
        }
        return Ok(());
    }

    let parser_out = args.parser.clone().expect("checked above");

    let request = prl::builder::BuildRequest {
        grammar: grammar_file.clone(),
        parser_out,
        actions_out: args.actions.clone(),
        trait_base: args.trait_name.clone(),
        max_k: args.lookahead,
        max_parsing_depth: args.max_parsing_depth,
        expanded_grammar_out: args.expanded.clone(),
        format_outputs: !args.no_rustfmt,
        // `-g` value if given; otherwise the grammar directive decides, with
        // LL(k) as the default.
        kind_override,
        // The CLI is not a build script — no cargo rerun instructions.
        cargo_integration: false,
    };

    let outcome = prl::builder::build(&request)
        .with_context(|| format!("generation failed for '{}'", request.grammar.display()))?;

    // The grammar type in the summary; for LL(k) grammars the placeholder `k`
    // is substituted with the maximum lookahead actually determined during
    // generation (the value baked into the parser as `LOOKAHEAD_K`).
    let kind_name = grammar_type_name(outcome.kind, outcome.llk_k);
    let directive_note = if outcome.from_directive {
        " (per %grammar_type)"
    } else {
        ""
    };

    let mut summary = format!(
        "Generated {} for grammar '{}' ({} productions, {kind_name} parser{directive_note}).",
        request.parser_out.display(),
        request.grammar.display(),
        outcome.productions,
    );

    if let Some(actions_out) = &outcome.actions_written {
        let base = args
            .trait_name
            .as_deref()
            .map(String::from)
            .unwrap_or_else(|| {
                prl::generators::grammar_trait::pascal_case(&file_stem(grammar_file))
            });
        summary.push_str(&format!(
            " Generated {} (trait '{base}GrammarTrait').",
            actions_out.display()
        ));
    }

    if let Some(note) = &outcome.format_note {
        summary.push_str(&format!(" Note: {note}"));
    }

    println!("{summary}");
    Ok(())
}

// ---------------------------------------------------------------------------
// analysis tools: first / follow / decidable / conflicts
// ---------------------------------------------------------------------------

/// Validate the requested lookahead bound once, up front — [`SetCache`][prl::analysis::SetCache]
/// would only panic on an out-of-range k.
fn check_k(k: usize) -> Result<()> {
    if !(1..=prl::analysis::MAX_K).contains(&k) {
        bail!("lookahead -k must be in 1..={}", prl::analysis::MAX_K);
    }
    Ok(())
}

/// Terminal name table for human-readable set dumps (same display names the
/// generated parser embeds, so dumps match error messages).
fn terminal_names(cfg: &prl::grammar::Cfg) -> Vec<String> {
    prl::generators::terminal_display_names(cfg)
}

/// Refuse to apply an LL-only tool to a grammar that resolves to LALR(1).
///
/// A grammar counts as LALR(1) here exactly when it declares
/// `%grammar_type 'LALR(1)'` (the generation mode's `-l` override is resolved
/// by [`prl::builder::resolve_kind`] there, so this tool set never sees it).
/// Such grammars have no notion of predictive lookahead: FIRST/FOLLOW tuple
/// sets can never be made pairwise disjoint at any finite k, so applying
/// these tools would either fail obscurely or spin on sets that grow without
/// bound — abort up front with a message naming the tool instead.
fn require_llk(grammar_file: &Path, grammar: &prl::par_parser::Grammar, tool: &str) -> Result<()> {
    let (kind, _) = prl::builder::resolve_kind(grammar, None)?;
    if kind == prl::generators::ParserKind::LLK {
        return Ok(());
    }
    bail!(
        "grammar '{}' is an LALR(1) grammar per its %grammar_type directive; \
         `{tool}` only applies to LL(k) grammars",
        grammar_file.display()
    )
}

/// `prl first`: FIRST(k) per production and per non-terminal.
fn run_first_dump(args: &SetDumpArgs) -> Result<()> {
    check_k(args.lookahead)?;
    let (cfg, _grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    let mut sets = prl::analysis::SetCache::new(args.lookahead);
    let first = sets.get_first(&cfg, args.lookahead);
    let names = terminal_names(&cfg);

    println!("Per production:");
    for (i, set) in first.productions.iter().enumerate() {
        let lhs_name = &cfg.nonterminals[cfg.productions[i].lhs as usize].name;
        println!("  {} ({lhs_name}): {}", i, set.to_string(&names));
    }

    println!();
    println!("Per non-terminal:");
    for (i, set) in first.non_terminals.iter().enumerate() {
        println!("  {}: {}", cfg.nonterminals[i].name, set.to_string(&names));
    }
    Ok(())
}

/// `prl follow`: FOLLOW(k) per non-terminal.
fn run_follow_dump(args: &SetDumpArgs) -> Result<()> {
    check_k(args.lookahead)?;
    let (cfg, _grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    let mut sets = prl::analysis::SetCache::new(args.lookahead);
    let follow = sets.get_follow(&cfg, args.lookahead);
    let names = terminal_names(&cfg);

    for (i, set) in follow.non_terminals.iter().enumerate() {
        println!("  {}: {}", cfg.nonterminals[i].name, set.to_string(&names));
    }
    Ok(())
}

/// `prl decidable`: minimum lookahead per non-terminal and the grammar's
/// overall LL(k) limit. On a MaxKExceeded, points to `prl conflicts`.
fn run_decidable(args: &LookaheadArgs) -> Result<()> {
    check_k(args.lookahead)?;
    let (cfg, grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    require_llk(&args.grammar_file, &grammar, "decidable")?;

    let mut sets = prl::analysis::SetCache::new(args.lookahead);
    let mut k_max = 0usize;
    for nt in 0..cfg.nonterminals.len() {
        let nt_idx = nt as prl::grammar::NonTerminalIndex;
        let name = cfg.nonterminals[nt].name.clone();
        let k = match prl::analysis::decidable(&cfg, nt_idx, args.lookahead, &mut sets) {
            Ok(k) => k,
            Err(e) => bail!("{e}\nUse `prl conflicts` to see the conflicting production pairs."),
        };
        println!("  {name}: k={k}");
        k_max = k_max.max(k);
    }

    println!();
    println!("Grammar is LL({k_max})");
    Ok(())
}

/// `prl conflicts`: the production pairs whose lookahead k-tuples overlap at
/// the given k, with the tuple sets and their intersection. prl-specific —
/// parol's `decidable` only lists the names of conflicting non-terminals.
fn run_conflicts(args: &LookaheadArgs) -> Result<()> {
    check_k(args.lookahead)?;
    let (cfg, grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    require_llk(&args.grammar_file, &grammar, "conflicts")?;

    let mut sets = prl::analysis::SetCache::new(args.lookahead);
    let names = terminal_names(&cfg);
    let mut found_any = false;

    for nt in 0..cfg.nonterminals.len() {
        let nt_idx = nt as prl::grammar::NonTerminalIndex;
        let conflicts = prl::analysis::explain_conflicts(&cfg, nt_idx, args.lookahead, &mut sets)?;
        if conflicts.is_empty() {
            continue;
        }
        found_any = true;
        println!(
            "Conflicts for non-terminal '{}':",
            cfg.nonterminals[nt].name
        );
        for (p1, t1, p2, t2) in &conflicts {
            let lhs1 = &cfg.nonterminals[cfg.productions[*p1 as usize].lhs as usize].name;
            let lhs2 = &cfg.nonterminals[cfg.productions[*p2 as usize].lhs as usize].name;
            println!("  Conflict in productions {p1} ({lhs1}) and {p2} ({lhs2}):");
            println!("    {p1}: {}", t1.to_string(&names));
            println!("    {p2}: {}", t2.to_string(&names));
            let intersection = t1.intersection(t2);
            println!("    ∩: {}", intersection.to_string(&names));
        }
    }

    if !found_any {
        println!("No conflicts found at k={}.", args.lookahead);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// analysis tools: calculate-k-tuples / format / left-recursions / left-factor
// ---------------------------------------------------------------------------

/// `prl calculate-k-tuples`: the lookahead k-tuples of every production, one
/// production per pair of lines (index comment, then the set).
fn run_calculate_k_tuples(args: &SetDumpArgs) -> Result<()> {
    check_k(args.lookahead)?;
    let (cfg, grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    require_llk(&args.grammar_file, &grammar, "calculate-k-tuples")?;

    let mut sets = prl::analysis::SetCache::new(args.lookahead);
    let tuples = prl::analysis::calculate_k_tuples(&cfg, args.lookahead, &mut sets)?;
    let names = terminal_names(&cfg);

    for (prod_num, k_tuples) in tuples.iter() {
        // Rendered like a production line (`Name /* Vec<T>::Push */: rhs;`).
        println!(
            "/* {} */ {}",
            prod_num,
            prl::conversions::par::render_production(&cfg, &cfg.productions[*prod_num as usize])
        );
        println!("    {}", k_tuples.to_string(&names));
    }
    Ok(())
}

/// `prl format`: print the grammar in normalized PAR form (transformed, with
/// index comments and provenance annotations — parol's behavior).
fn run_format(args: &FormatArgs) -> Result<()> {
    let (cfg, grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    print!(
        "{}",
        prl::conversions::par::render_par_string(&cfg, &grammar, true)
    );
    Ok(())
}

/// `prl left-recursions`: report non-terminals involved in direct or
/// indirect left recursion.
fn run_left_recursions(args: &GrammarFileArgs) -> Result<()> {
    let (cfg, _grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    let recursions = prl::analysis::detect_left_recursive_non_terminals(&cfg);
    if recursions.is_empty() {
        println!("No left recursions found!");
    } else {
        println!("Found {} left recursive non-terminals:", recursions.len());
        for nt in &recursions {
            println!("{}", cfg.nonterminals[*nt as usize].name);
        }
    }
    Ok(())
}

/// `prl left-factor`: rewrite the grammar free of left recursion and output
/// it (stdout by default, `-o/--output-file` for a file).
fn run_left_factor(args: &LeftFactorArgs) -> Result<()> {
    let (cfg, grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    require_llk(&args.grammar_file, &grammar, "left-factor")?;

    let factored = prl::grammar::left_factoring::left_factor(&cfg);
    // Keep the original grammar's prolog metadata (title/comment/type).
    let rendered = prl::conversions::par::render_par_string(&factored, &grammar, true);
    match &args.output_file {
        Some(path) => std::fs::write(path, rendered)
            .with_context(|| format!("cannot write '{}'", path.display()))?,
        None => print!("{rendered}"),
    }
    Ok(())
}

/// `prl productivity`: report non-productive non-terminals (parol's message
/// layout). No LL(k) guard — productivity is defined for any grammar.
fn run_productivity(args: &GrammarFileArgs) -> Result<()> {
    let (cfg, _grammar) = prl::builder::obtain_cfg(&args.grammar_file)?;
    let non_productive = prl::analysis::non_productive_non_terminals(&cfg);
    if non_productive.is_empty() {
        println!("No non-productive non-terminals found!");
    } else {
        println!("Non-productive non-terminals:");
        for nt in &non_productive {
            println!("  {}", cfg.nonterminals[*nt as usize].name);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// prl new — project scaffolding
// ---------------------------------------------------------------------------

fn new_project(args: &NewArgs) -> Result<()> {
    if args.bin && args.lib {
        bail!("choose either --bin or --lib, not both");
    }
    let is_bin = args.bin;

    let dir_name = args
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            anyhow::anyhow!("cannot derive crate name from '{}'", args.path.display())
        })?;
    let crate_name = args
        .name
        .as_deref()
        .map(snake_case)
        .unwrap_or_else(|| snake_case(dir_name));

    let root = args.path.as_path();
    std::fs::create_dir_all(root).with_context(|| format!("cannot create '{}'", root.display()))?;
    std::fs::create_dir_all(root.join("src"))?;

    let grammar_path = root.join(format!("{crate_name}.par"));
    if grammar_path.exists() {
        bail!("grammar file '{}' already exists", grammar_path.display());
    }

    std::fs::write(&grammar_path, GRAMMAR_TEMPLATE)?;
    std::fs::write(root.join("build.rs"), build_rs_source(&crate_name))?;
    std::fs::write(
        root.join("Cargo.toml"),
        cargo_toml_source(&crate_name, args.prl_path.as_deref()),
    )?;
    if is_bin {
        std::fs::write(root.join("src/main.rs"), main_rs_source(&crate_name))?;
    } else {
        std::fs::write(root.join("src/lib.rs"), lib_rs_source(&crate_name))?;
    }

    // Generate the parser and grammar trait right away (formatted, like the
    // builder does for every build) so the fresh project is complete: the
    // modules declared by main.rs/lib.rs exist — `cargo fmt --check` passes
    // out of the box, and the first `cargo run` works without further steps.
    let outcome = prl::builder::build(&prl::builder::BuildRequest {
        grammar: grammar_path.clone(),
        parser_out: root.join(format!("src/{crate_name}_parser.rs")),
        actions_out: Some(root.join(format!("src/{crate_name}_grammar_trait.rs"))),
        // Not a build script — no cargo rerun instructions.
        cargo_integration: false,
        ..Default::default()
    })
    .with_context(|| "initial parser generation failed")?;
    if let Some(note) = &outcome.format_note {
        println!("note: {note}");
    }

    // The hand-written templates come out rustfmt-formatted too (the generated
    // modules now exist, so they resolve). A missing rustfmt is a note, not a
    // failure.
    let template_files = vec![
        root.join("build.rs"),
        if is_bin {
            root.join("src/main.rs")
        } else {
            root.join("src/lib.rs")
        },
    ];
    if let Some(note) = prl::builder::format_with_rustfmt(&template_files) {
        println!("note: {note}");
    }
    std::fs::write(
        root.join(".gitignore"),
        format!("/target\n/src/{crate_name}_parser.rs\n/src/{crate_name}_grammar_trait.rs\n"),
    )?;

    let kind = if is_bin { "binary" } else { "library" };
    let next_step = if is_bin {
        "`cargo run -- <FILE>` (the binary parses the file passed as argument)"
    } else {
        "`cargo test` to exercise the parser"
    };
    println!(
        "Created crate '{crate_name}' in {root_disp} ({kind}).\n\
         Next: `cd {root_disp}` and {next_step}; build.rs regenerates the parser \
         from {crate_name}.par on every build.",
        root_disp = root.display(),
    );
    Ok(())
}

/// snake_case of an arbitrary name (same rules as the generator's field naming).
fn snake_case(name: &str) -> String {
    name.split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("_")
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("grammar")
        .to_string()
}

/// Minimal grammar demonstrating literals, a regex terminal and the
/// generated lossless tree.
const GRAMMAR_TEMPLATE: &str = "%start Greeting\n%title \"Greeting grammar\"\n\n%%\n\nGreeting: 'hello' Name '!';\n\nName: /[a-zA-Z]+/;\n";

/// A path in forward-slash form, safe inside TOML string literals on all
/// platforms (cargo accepts `/` on Windows too).
fn toml_safe_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// The generated project's Cargo.toml. Versioned dependencies mirror the
/// prl version being compiled; `--prl-path` switches both to path deps
/// against a local checkout (without the CLI feature, which is build-time
/// only anyway).
fn cargo_toml_source(crate_name: &str, prl_path: Option<&Path>) -> String {
    let runtime_dep = match prl_path {
        Some(base) => format!(
            "prl_runtime = {{ path = \"{base}/crates/prl_runtime\" }}",
            base = toml_safe_path(base)
        ),
        None => format!(
            "prl_runtime = {{ version = \"{}\" }}",
            env!("CARGO_PKG_VERSION")
        ),
    };
    let generator_dep = match prl_path {
        Some(base) => format!(
            "prl = {{ path = \"{base}/crates/prl\", default-features = false }}",
            base = toml_safe_path(base)
        ),
        None => format!(
            "prl = {{ version = \"{}\", default-features = false }}",
            env!("CARGO_PKG_VERSION")
        ),
    };

    format!(
        "[package]\n\
name = \"{crate_name}\"\n\
version = \"0.1.0\"\n\
edition = \"2021\"\n\
\n\
[dependencies]\n\
{runtime_dep}\n\
\n\
[build-dependencies]\n\
{generator_dep}\n"
    )
}

/// build.rs: regenerate the parser; cargo's `rerun-if-changed` instruction
/// emitted by prl makes cargo re-run this script exactly when the grammar
/// file changes.
fn build_rs_source(crate_name: &str) -> String {
    format!(
        "use prl::builder;\n\
\n\
fn main() {{\n\
    builder::build(&builder::BuildRequest {{\n\
        grammar: \"{crate_name}.par\".into(),\n\
        parser_out: \"src/{crate_name}_parser.rs\".into(),\n\
        actions_out: Some(\"src/{crate_name}_grammar_trait.rs\".into()),\n\
        ..Default::default()\n\
    }})\n\
    .expect(\"prl generation failed\");\n\
}}\n"
    )
}

/// Shared demo body for both the bin and lib variants.
fn demo_body(crate_name: &str) -> String {
    let stem = snake_case(crate_name);
    format!(
        "mod {stem}_grammar_trait; // generated by build.rs\n\
mod {stem}_parser; // generated by build.rs\n\
\n\
#[derive(Default)]\n\
struct Collector;\n\
impl<'t> {stem}_grammar_trait::{base}GrammarTrait<'t> for Collector {{}}\n\
\n\
pub fn parse_content(input: &str, file_name: &str) -> prl_runtime::errors::Result<prl_runtime::tree::Tree> {{\n\
    let mut collector = Collector;\n\
    let mut adapter = {stem}_grammar_trait::{base}GrammarAuto::new(&mut collector);\n\
    {stem}_parser::Parser::new().parse(\n\
        input,\n\
        prl_runtime::location::FileName::from(file_name),\n\
        &mut adapter,\n\
    )\n}}\n",
        base = prl::generators::grammar_trait::pascal_case(crate_name),
    )
}

fn main_rs_source(crate_name: &str) -> String {
    let body = demo_body(crate_name);
    format!(
        "//! {crate_name} — scaffolded by `prl new`.\n\
         //!\n\
         //! Parses the contents of a file given as the first argument:\n\
         //!\n\
         //! ```sh\n\
         //! cargo run -- input.txt\n\
         //! ```\n\
         \n\
         {body}\n\
         fn main() -> prl_runtime::errors::Result<()> {{\n\
             let Some(path) = std::env::args().nth(1) else {{\n\
                 eprintln!(\"usage: {crate_name} <FILE>\");\n\
                 return Err(prl_runtime::errors::ParserError::DataError(\n\
                     \"no input file given\".to_string()\n\
                 ));\n\
             }};\n\
\n\
             let contents = std::fs::read_to_string(&path).map_err(|e| {{\n\
                 prl_runtime::errors::ParserError::DataError(\n\
                     format!(\"cannot read '{{path}}': {{e}}\")\n\
                 )\n\
             }})?;\n\
\n\
             let tree = parse_content(&contents, &path)?;\n\
             println!(\"{{}}\", tree.render());\n\
             Ok(())\n\
         }}\n"
    )
}

fn lib_rs_source(crate_name: &str) -> String {
    let body = demo_body(crate_name);
    format!(
        "//! {crate_name} — scaffolded by `prl new`.\n\
\n\
{body}\n\
#[cfg(test)]\n\
mod tests {{\n\
    use super::*;\n\
\n\
    #[test]\n\
    fn parses_sample_input() {{\n\
        parse_content(\"hello world!\", \"input.txt\")\n\
            .expect(\"sample input must parse\");\n\
    }}\n\
}}\n"
    )
}
