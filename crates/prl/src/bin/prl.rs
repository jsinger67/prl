//! `prl` — the command-line interface of the prl parser generator.
//!
//! With no subcommand it generates a parser from a `.par` grammar file:
//! a self-contained parser source (all grammar tables baked in, depends only
//! on `prl_runtime`) plus an optional semantic-action grammar trait. The
//! parser kind defaults to the grammar file's `%grammar_type` directive
//! (LL(k) if absent); `-l` overrides it with LALR(1). Outputs are formatted
//! with rustfmt as part of generation.
//!
//! `prl new` scaffolds a complete crate — grammar, `build.rs` regeneration
//! wiring and a working demo main/lib — so a user can start from nothing
//! with `cargo build`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};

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
}

/// Flags of the default (generation) mode.
#[derive(Parser)]
struct GenerateArgs {
    /// Input grammar file (`.par`). Required in generation mode; the CLI
    /// also exposes `prl new` for scaffolding.
    #[arg(short, long)]
    file: Option<PathBuf>,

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

fn main() -> Result<()> {
    // Install the stderr logger; verbosity is controlled via RUST_LOG
    // (e.g. `RUST_LOG=prl=debug` or `RUST_LOG=trace`). Failures are ignored:
    // a second init (or RUST_LOG=off) must not break generation.
    let _ = env_logger::try_init();

    let cli = Cli::parse();
    if let Some(Command::New(args)) = &cli.command {
        return new_project(args);
    }
    run_generate(&cli.generate)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// generation (default mode)
// ---------------------------------------------------------------------------

fn run_generate(args: &GenerateArgs) -> Result<()> {
    let grammar_file = args.file.as_ref().ok_or_else(|| {
        anyhow::anyhow!("--file <FILE> is required in generation mode (use `prl new` to scaffold)")
    })?;
    let parser_out = match &args.parser {
        Some(p) => p.clone(),
        None => PathBuf::from(format!("{}_parser.rs", file_stem(grammar_file))),
    };

    let request = prl::builder::BuildRequest {
        grammar: grammar_file.clone(),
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
    std::fs::write(
        root.join(".gitignore"),
        format!("/target\n/src/{crate_name}_parser.rs\n/src/{crate_name}_grammar_trait.rs\n"),
    )?;

    let kind = if is_bin { "binary" } else { "library" };
    println!(
        "Created crate '{crate_name}' in {root_disp} ({kind}).\n\
         Next: `cd {root_disp}` and `cargo run` — build.rs regenerates the parser \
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

/// build.rs: regenerate the parser whenever the grammar changed.
fn build_rs_source(crate_name: &str) -> String {
    format!(
        "use prl::builder;\n\
\n\
fn main() {{\n\
    builder::regenerate_if_changed(&builder::BuildRequest {{\n\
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
pub fn parse_greeting(input: &str) -> prl_runtime::errors::Result<prl_runtime::tree::Tree> {{\n\
    let mut collector = Collector;\n\
    let mut adapter = {stem}_grammar_trait::{base}GrammarAuto::new(&mut collector);\n\
    {stem}_parser::Parser::new().parse(\n\
        input,\n\
        prl_runtime::location::FileName::from(\"greeting\"),\n\
        &mut adapter,\n\
    )\n}}\n",
        base = prl::generators::grammar_trait::pascal_case(crate_name),
    )
}

fn main_rs_source(crate_name: &str) -> String {
    let body = demo_body(crate_name);
    format!(
        "//! {crate_name} — scaffolded by `prl new`.\n\
\n\
{body}\n\
fn main() -> prl_runtime::errors::Result<()> {{\n\
    let tree = parse_greeting(\"hello prl!\")?;\n\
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
    fn parses_a_greeting() {{\n\
        parse_greeting(\"hello world!\").expect(\"sample input must parse\");\n\
    }}\n\
}}\n"
    )
}
