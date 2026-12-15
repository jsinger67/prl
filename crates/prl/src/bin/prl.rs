//! `prl` — the command-line interface of the prl parser generator.
//!
//! Reads a `.par` grammar file and writes an LL(k) parser source file that
//! is self-contained (all grammar tables baked in) and depends only on
//! `prl_runtime`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;

/// Generate an LL(k) parser from a prl grammar file.
#[derive(Parser)]
#[command(version, about = "prl — an LL(k) parser generator for Rust")]
struct Args {
    /// Input grammar file (`.par`).
    #[arg(short, long)]
    file: PathBuf,

    /// Output parser source file. Defaults to `<grammar-stem>_parser.rs`
    /// in the current directory.
    #[arg(short = 'p', long)]
    parser: Option<PathBuf>,

    /// Maximum lookahead used during analysis (FIRST/FOLLOW k-tuples).
    /// The baked-in parsers' token streams use the actual per-non-terminal
    /// limit, which never exceeds this value.
    #[arg(short = 'k', long, default_value_t = 5)]
    lookahead: usize,
}

fn main() -> Result<()> {
    let args = Args::parse();
    run(&args.file, args.parser.as_deref(), args.lookahead)?;
    Ok(())
}

/// The CLI backend (plain helper; exercised through the binary in tests).
fn run(grammar_path: &Path, parser_path: Option<&Path>, max_k: usize) -> Result<()> {
    let grammar_src = std::fs::read_to_string(grammar_path)
        .with_context(|| format!("cannot read grammar '{}'", grammar_path.display()))?;

    let grammar = prl::par_parser::parse_grammar(&grammar_src)
        .with_context(|| format!("grammar '{}' has parse errors", grammar_path.display()))?;
    let cfg = prl::grammar::transform::build_cfg(&grammar)
        .context("grammar transformation failed")?;

    let source = prl::generators::generate_parser_source(
        &cfg,
        &prl::generators::GeneratorOptions { max_k },
    )
    .context("parser generation failed")?;

    let out_path: PathBuf = match parser_path {
        Some(p) => p.to_path_buf(),
        None => {
            let stem = grammar_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("grammar");
            PathBuf::from(format!("{stem}_parser.rs"))
        }
    };

    std::fs::write(&out_path, source)
        .with_context(|| format!("cannot write parser '{}'", out_path.display()))?;

    println!(
        "Generated {} for grammar '{}' ({} productions).",
        out_path.display(),
        grammar_path.display(),
        cfg.productions.len()
    );
    Ok(())
}