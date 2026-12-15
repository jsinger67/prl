//! `prl` — the command-line interface of the prl parser generator.
//!
//! Reads a `.par` grammar file and writes a self-contained parser source file
//! (all grammar tables baked in, depends only on `prl_runtime`). By default
//! an LL(k) parser is generated; `-l` generates an LALR(1) parser instead.
//! With `-a`, also writes the semantic-action grammar trait (AST struct types,
//! user hook trait, auto adapter) — the same trait file works with both kinds.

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

    /// Generate an LALR(1) parse-table parser instead of the default LL(k).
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
}

fn main() -> Result<()> {
    let args = Args::parse();
    run(
        &args.file,
        args.parser.as_deref(),
        args.actions.as_deref(),
        args.trait_name.as_deref(),
        args.lalr,
        args.lookahead,
    )?;
    Ok(())
}

/// The CLI backend (plain helper; exercised through the binary in tests).
fn run(
    grammar_path: &Path,
    parser_path: Option<&Path>,
    actions_path: Option<&Path>,
    trait_name: Option<&str>,
    lalr: bool,
    max_k: usize,
) -> Result<()> {
    let grammar_src = std::fs::read_to_string(grammar_path)
        .with_context(|| format!("cannot read grammar '{}'", grammar_path.display()))?;

    let grammar = prl::par_parser::parse_grammar(&grammar_src)
        .with_context(|| format!("grammar '{}' has parse errors", grammar_path.display()))?;
    let cfg = prl::grammar::transform::build_cfg(&grammar)
        .context("grammar transformation failed")?;

    let kind = if lalr {
        prl::generators::ParserKind::LALR
    } else {
        prl::generators::ParserKind::LLK
    };
    let source = prl::generators::generate_parser_source(
        &cfg,
        &prl::generators::GeneratorOptions { kind, max_k },
    )
    .context("parser generation failed")?;

    let out_path: PathBuf = match parser_path {
        Some(p) => p.to_path_buf(),
        None => {
            let stem = grammar_stem(grammar_path);
            PathBuf::from(format!("{stem}_parser.rs"))
        }
    };

    std::fs::write(&out_path, source)
        .with_context(|| format!("cannot write parser '{}'", out_path.display()))?;

    let mut summary = format!(
        "Generated {} for grammar '{}' ({} productions, {} parser).",
        out_path.display(),
        grammar_path.display(),
        cfg.productions.len(),
        if lalr { "LALR(1)" } else { "LL(k)" }
    );

    if let Some(actions_out) = actions_path {
        let base = trait_name.map(String::from).unwrap_or_else(|| {
            prl::generators::grammar_trait::pascal_case(&grammar_stem(grammar_path))
        });
        let trait_source = prl::generators::grammar_trait::generate_grammar_trait_source(
            &cfg,
            &base,
        )
        .context("grammar trait generation failed")?;
        std::fs::write(actions_out, trait_source)
            .with_context(|| format!("cannot write trait '{}'", actions_out.display()))?;
        summary.push_str(&format!(
            " Generated {} (trait '{base}'GrammarTrait).",
            actions_out.display()
        ));
    }

    println!("{summary}");
    Ok(())
}

fn grammar_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("grammar")
        .to_string()
}