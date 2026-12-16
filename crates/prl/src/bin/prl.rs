//! `prl` — the command-line interface of the prl parser generator.
//!
//! Reads a `.par` grammar file and writes a self-contained parser source file
//! (all grammar tables baked in, depends only on `prl_runtime`) plus an
//! optional semantic-action grammar trait. The parser kind defaults to the
//! grammar file's `%grammar_type` directive (LL(k) if absent); `-l` overrides
//! it with LALR(1).
//!
//! All generation goes through [`prl::builder`] — the same public API that
//! consumer crates use from their `build.rs`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;

/// Generate a parser from a prl grammar file.
#[derive(Parser)]
#[command(version, about = "prl — an LL(k)/LALR(1) parser generator for Rust")]
struct Args {
    /// Input grammar file (`.par`).
    #[arg(short, long)]
    file: PathBuf,

    /// Output parser source file. Defaults to `<grammar-stem>_parser.rs`
    /// in the current directory.
    #[arg(short = 'p', long)]
    parser: Option<PathBuf>,

    /// Generate an LALR(1) parse-table parser instead of the kind given by
    /// `%grammar_type` (default: LL(k)).
    #[arg(short = 'l', long)]
    lalr: bool,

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

    /// Skip the final rustfmt pass over the generated files (they are
    /// formatted by default when the rustfmt binary is available).
    #[arg(long)]
    no_rustfmt: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let parser_out = match &args.parser {
        Some(p) => p.clone(),
        None => PathBuf::from(format!("{}_parser.rs", file_stem(&args.file))),
    };

    let request = prl::builder::BuildRequest {
        grammar: args.file.clone(),
        parser_out,
        actions_out: args.actions.clone(),
        trait_base: args.trait_name.clone(),
        max_k: args.lookahead,
        format_outputs: !args.no_rustfmt,
        kind_override: if args.lalr {
            Some(prl::generators::ParserKind::LALR)
        } else {
            None // grammar directive decides, LL(k) default
        },
    };

    let outcome = prl::builder::build(&request)
        .with_context(|| format!("generation failed for '{}'", request.grammar.display()))?;

    let kind_name = match outcome.kind {
        prl::generators::ParserKind::LALR => "LALR(1)",
        prl::generators::ParserKind::LLK => "LL(k)",
    };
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
            .unwrap_or_else(|| prl::generators::grammar_trait::pascal_case(&file_stem(&args.file)));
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

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("grammar")
        .to_string()
}
