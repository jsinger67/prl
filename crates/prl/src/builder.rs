//! Public build API — the same pipeline the `prl` CLI runs, exposed as a
//! library so consumer crates can regenerate their parsers from `build.rs`.
//!
//! ```ignore
//! // build.rs of a crate using prl
//! fn main() {
//!     prl::builder::build(
//!         &prl::builder::BuildRequest {
//!             grammar: "src/grammar/json.par".into(),
//!             parser_out: "generated/parser.rs".into(),
//!             actions_out: Some("generated/grammar_trait.rs".into()),
//!             ..Default::default()
//!         },
//!     )
//!     .expect("prl generation failed");
//! }
//! ```
//!
//! ## Cargo integration
//!
//! When running inside a cargo build script (detected via `OUT_DIR` and
//! `CARGO_MANIFEST_DIR`, as parol does), [`BuildRequest::cargo_integration`]
//! is on by default: each [`build`] emits the official
//! [`rerun-if-changed=<grammar>`](https://doc.rust-lang.org/stable/cargo/reference/build-scripts.html#change-detection)
//! instruction, so **cargo** owns change detection and re-runs the build
//! script exactly when the grammar (or a build dependency such as `prl`
//! itself) changed. No content-hash bookkeeping in the generated files is
//! involved — outputs are regenerated on every execution of the build
//! script, which is precisely when they must change.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use log::debug;

use crate::generators::ParserKind;
use crate::grammar::{transform::build_cfg, Cfg};
use crate::par_parser::{parse_grammar, Grammar};

/// One generation run: grammar input, output targets and options.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    /// Input `.par` grammar file.
    pub grammar: PathBuf,
    /// Output parser source (always written).
    pub parser_out: PathBuf,
    /// Optional output for the semantic-action grammar trait.
    pub actions_out: Option<PathBuf>,
    /// Base name of generated trait/adapter types; defaults to the
    /// PascalCase grammar file stem.
    pub trait_base: Option<String>,
    /// Maximum lookahead used during analysis (FIRST/FOLLOW k-tuples).
    pub max_k: usize,
    /// Explicit parser-kind override (the CLI's `-l`). `None` consults the
    /// grammar file's `%grammar_type` directive, falling back to LL(k).
    pub kind_override: Option<ParserKind>,
    /// Optional runtime limit on production nesting depth in generated
    /// parsers (`--max-parsing-depth`); deeply nested inputs would otherwise
    /// recurse until the stack overflows. `None` disables the check (the
    /// default). Push-semantics productions do not count towards the depth.
    pub max_parsing_depth: Option<usize>,
    /// Optional output for the expanded grammar (`-e`). The transformed
    /// grammar (EBNF flattened, one production per alternative) is written in
    /// PAR format with `/* i */` index comments — handy when referring to
    /// specific production indices that only exist in this form (parol's
    /// `--expanded`).
    pub expanded_grammar_out: Option<PathBuf>,
    /// Run `rustfmt` over the generated files after writing them, so they
    /// come out in repository style without a separate `cargo fmt`. A
    /// missing rustfmt binary is not fatal — the reason is reported via
    /// [`BuildOutcome::format_note`].
    pub format_outputs: bool,
    /// Emit cargo's official `rerun-if-changed=<grammar>` build-script
    /// instruction so that cargo decides when this generation has to run
    /// again. Defaults to *true* inside a cargo build script (detected via
    /// the `OUT_DIR` and `CARGO_MANIFEST_DIR` environment variables), false
    /// elsewhere — e.g. in the `prl` CLI.
    pub cargo_integration: bool,
}

impl Default for BuildRequest {
    fn default() -> Self {
        Self {
            grammar: PathBuf::new(),
            parser_out: PathBuf::new(),
            actions_out: None,
            trait_base: None,
            max_k: 5,
            kind_override: None,
            max_parsing_depth: None,
            expanded_grammar_out: None,
            format_outputs: true,
            cargo_integration: is_build_script(),
        }
    }
}

/// True when running inside a cargo build script. Only `OUT_DIR` would be
/// necessary in principle, but checking for a second variable makes sure we
/// are really under cargo — parol does the same detection. See
/// <https://is.gd/K6LyzQ> for the full list of build-script environment
/// variables.
fn is_build_script() -> bool {
    std::env::var_os("OUT_DIR").is_some() && std::env::var_os("CARGO_MANIFEST_DIR").is_some()
}

/// The cargo instruction telling it to re-run the build script whenever the
/// grammar file changes.
fn rerun_directive(grammar_path: &Path) -> String {
    format!("cargo:rerun-if-changed={}", grammar_path.display())
}

/// What a successful build produced.
#[derive(Debug)]
pub struct BuildOutcome {
    /// Parser kind actually used (after directive/override resolution).
    pub kind: ParserKind,
    /// `true` when the grammar file declared `%grammar_type` and it decided
    /// the kind (no override was given).
    pub from_directive: bool,
    /// Number of productions in the transformed grammar.
    pub productions: usize,
    /// Maximum lookahead the generated LL(k) parser actually needs — the
    /// value baked into the parser source as `LOOKAHEAD_K`. `None` for
    /// LALR(1), which has a fixed one-token lookahead and no such notion.
    pub llk_k: Option<usize>,
    /// Content hash of the input grammar (informational metadata only; not
    /// embedded into the generated output).
    pub grammar_hash: String,
    /// Written output files.
    pub parser_written: PathBuf,
    pub actions_written: Option<PathBuf>,
    /// `Some` when rustfmt formatting was requested but could not run
    /// (binary missing or failed) — generation itself succeeded.
    pub format_note: Option<String>,
}

/// Content hash of a file (std hasher — stable within a compiler release).
fn file_hash(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Read the grammar file and its hash.
fn read_grammar(grammar_path: &Path) -> Result<(String, String)> {
    let bytes = std::fs::read(grammar_path)
        .with_context(|| format!("cannot read grammar '{}'", grammar_path.display()))?;
    let src = String::from_utf8(bytes.clone())
        .with_context(|| format!("grammar '{}' is not valid UTF-8", grammar_path.display()))?;
    Ok((src, file_hash(&bytes)))
}

/// Read a grammar file, parse it and build the [`Cfg`] used by all analysis
/// stages. Shared entry point for the CLI analysis tools (`prl first`,
/// `prl follow`, `prl decidable`, `prl conflicts`) and reusable by embedders
/// that only need the transformed grammar.
pub fn obtain_cfg(grammar_path: &Path) -> Result<(Cfg, Grammar)> {
    debug!("reading grammar...");
    let (src, _hash) = read_grammar(grammar_path)?;
    let grammar = parse_grammar(&src)
        .with_context(|| format!("grammar '{}' has parse errors", grammar_path.display()))?;
    debug!("grammar parsed.");
    let cfg = build_cfg(&grammar).context("grammar transformation failed")?;
    Ok((cfg, grammar))
}

/// The parser-kind vocabulary shared by the `%grammar_type` directive and
/// the CLI's `-g/--grammar-type`: case-insensitive `LL(k)` or `LALR(1)`
/// (legacy spelling `LR(1)` accepted). `None` for anything else, so callers
/// can craft their own error context; new parser kinds extend this match —
/// the single source of truth for spellings.
pub fn parse_grammar_type(spec: &str) -> Option<ParserKind> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "ll(k)" => Some(ParserKind::LLK),
        "lalr(1)" | "lr(1)" => Some(ParserKind::LALR),
        _ => None,
    }
}

/// Resolve the parser kind: explicit override first (the CLI's `-g`), then
/// the grammar file's `%grammar_type` directive, finally the LL(k) default.
/// Public so callers — e.g. the CLI's check-only mode — report exactly the
/// type generation would use, including validation of unsupported directive
/// values.
pub fn resolve_kind(
    grammar: &Grammar,
    kind_override: Option<ParserKind>,
) -> Result<(ParserKind, bool)> {
    if let Some(kind) = kind_override {
        return Ok((kind, false));
    }
    if let Some(spec) = grammar.grammar_type.as_ref() {
        match parse_grammar_type(spec) {
            Some(kind) => return Ok((kind, true)),
            None => bail!("unsupported %grammar_type '{spec}': expected 'LL(k)' or 'LALR(1)'"),
        }
    }
    Ok((ParserKind::LLK, false))
}

/// True when the grammar declares (or defaults to) the LL(k) parser type.
/// LALR(1) grammars have no notion of LL decidability; the analysis tools
/// reject them just like parol does.
pub fn is_llk(grammar: &Grammar) -> bool {
    let spec = grammar
        .grammar_type
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    matches!(spec.as_deref(), None | Some("ll(k)"))
}

/// Generate parser (and optionally trait) sources from the grammar file and
/// write them, including the rebuild marker. Runs unconditionally — cargo's
/// `rerun-if-changed` instruction (when [`BuildRequest::cargo_integration`]
/// is on) decides when this is invoked at all.
pub fn build(request: &BuildRequest) -> Result<BuildOutcome> {
    if request.cargo_integration {
        // Official change detection: cargo re-runs the build script exactly
        // when the grammar file changes (or a build dependency does).
        println!("{}", rerun_directive(&request.grammar));
    }

    debug!("reading grammar...");
    let (src, hash) = read_grammar(&request.grammar)?;

    let grammar = parse_grammar(&src)
        .with_context(|| format!("grammar '{}' has parse errors", request.grammar.display()))?;
    debug!("grammar parsed.");
    let cfg = build_cfg(&grammar).context("grammar transformation failed")?;
    debug!("cfg built.");

    // The expanded grammar is the transformed grammar rendered in PAR format
    // with index comments (parol's `-e` output); it is written right after
    // the transformation so a failing generation step doesn't suppress it.
    if let Some(expanded_out) = &request.expanded_grammar_out {
        debug!("writing expanded grammar...");
        let expanded = crate::conversions::par::render_par_string(&cfg, &grammar, true);
        std::fs::write(expanded_out, expanded).with_context(|| {
            format!("cannot write expanded grammar '{}'", expanded_out.display())
        })?;
    }

    let (kind, from_directive) = resolve_kind(&grammar, request.kind_override)?;

    let generated = crate::generators::generate_parser_source(
        &cfg,
        &crate::generators::GeneratorOptions {
            kind,
            max_k: request.max_k,
            max_parsing_depth: request.max_parsing_depth,
        },
    )
    .context("parser generation failed")?;

    std::fs::write(&request.parser_out, &generated.source)
        .with_context(|| format!("cannot write parser '{}'", request.parser_out.display()))?;

    let mut written: Vec<PathBuf> = vec![request.parser_out.clone()];
    if let Some(actions_out) = &request.actions_out {
        let base = request.trait_base.clone().unwrap_or_else(|| {
            crate::generators::grammar_trait::pascal_case(&file_stem(&request.grammar))
        });
        let trait_source =
            crate::generators::grammar_trait::generate_grammar_trait_source(&cfg, &base)
                .context("grammar trait generation failed")?;
        std::fs::write(actions_out, trait_source)?;
        written.push(actions_out.clone());
    }

    // Generated code comes out rustfmt-formatted (opt-out via the request).
    let format_note = request
        .format_outputs
        .then(|| format_with_rustfmt(&written))
        .flatten();

    Ok(BuildOutcome {
        kind,
        from_directive,
        productions: cfg.productions.len(),
        llk_k: generated.llk_k,
        grammar_hash: hash,
        parser_written: written[0].clone(),
        actions_written: written.into_iter().nth(1),
        format_note,
    })
}

/// Format the given Rust sources with rustfmt (`--edition 2021`), so they
/// pass `cargo fmt --check` without a separate formatting pass. A missing or
/// failing rustfmt is reported via the returned note (not fatal). Also used
/// by the `prl new` scaffold for its template files.
pub fn format_with_rustfmt(paths: &[PathBuf]) -> Option<String> {
    let mut failure = None;
    for path in paths {
        let result = Command::new("rustfmt")
            .arg("--edition")
            .arg("2021")
            .arg(path)
            .status();
        match result {
            Ok(status) if status.success() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Some("rustfmt binary not found; outputs left unformatted".to_string());
            }
            _ => failure = Some(format!("rustfmt failed on '{}'", path.display())),
        }
    }
    failure.map(|msg| format!("{msg}; outputs left unformatted"))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("grammar")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prl_builder_test_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_grammar(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).expect("write grammar");
        path
    }

    const GRAMMAR: &str = "%start Calc\n%%\nCalc: Term '+' Term;\nTerm: Num;\nNum: /[0-9]+/;\n";

    #[test]
    fn test_build_writes_marked_outputs() {
        let dir = temp_dir("build");
        let grammar = write_grammar(&dir, "calc.par", GRAMMAR);
        let request = BuildRequest {
            grammar: grammar.clone(),
            parser_out: dir.join("parser.rs"),
            actions_out: Some(dir.join("trait.rs")),
            ..Default::default()
        };
        let outcome = build(&request).expect("build");
        assert_eq!(outcome.productions, 3);
        assert!(!outcome.from_directive);
        for path in [&request.parser_out, &dir.join("trait.rs")] {
            let source = std::fs::read_to_string(path).unwrap();
            assert!(
                source.starts_with("//! Generated by prl"),
                "bad header in {path:?}"
            );
            assert!(
                !source.contains("prl-generated-by"),
                "marker still emitted for {path:?}"
            );
        }
    }

    #[test]
    fn test_kind_from_directive_and_override() {
        let dir = temp_dir("kind");
        let grammar = write_grammar(
            &dir,
            "lalr.par",
            "%start Calc\n%grammar_type 'LALR(1)'\n%%\nCalc: Num;\nNum: /[0-9]+/;\n",
        );
        let parser_out = dir.join("p.rs");

        // Directive decides.
        let outcome = build(&BuildRequest {
            grammar: grammar.clone(),
            parser_out: parser_out.clone(),
            ..Default::default()
        })
        .expect("build with directive");
        assert_eq!(outcome.kind, ParserKind::LALR);
        assert!(outcome.from_directive);

        // Explicit override wins over the directive.
        let outcome = build(&BuildRequest {
            grammar: grammar.clone(),
            parser_out: parser_out.clone(),
            kind_override: Some(ParserKind::LLK),
            ..Default::default()
        })
        .expect("build with override");
        assert_eq!(outcome.kind, ParserKind::LLK);
        assert!(!outcome.from_directive);

        // Unsupported directive value fails.
        let bad = write_grammar(
            &dir,
            "bad.par",
            "%start Calc\n%grammar_type 'LR-3'\n%%\nCalc: Num;\nNum: /[0-9]+/;\n",
        );
        let err = build(&BuildRequest {
            grammar: bad,
            parser_out: dir.join("p2.rs"),
            ..Default::default()
        })
        .unwrap_err();
        assert!(err.to_string().contains("%grammar_type"), "{err}");
    }

    #[test]
    fn test_format_outputs_runs_rustfmt() {
        // Only meaningful where a rustfmt binary exists; skip otherwise.
        if Command::new("rustfmt").arg("--version").status().is_err() {
            return;
        }
        let dir = temp_dir("format");
        let grammar = write_grammar(&dir, "calc.par", GRAMMAR);
        let request = BuildRequest {
            grammar: grammar.clone(),
            parser_out: dir.join("parser.rs"),
            ..Default::default()
        };
        let outcome = build(&request).expect("build");
        assert_eq!(outcome.format_note, None, "rustfmt should have run cleanly");
    }

    #[test]
    fn test_rerun_directive_is_cargos_change_detection_instruction() {
        let dir = temp_dir("rerun");
        let grammar = write_grammar(&dir, "calc.par", GRAMMAR);
        assert_eq!(
            rerun_directive(&grammar),
            format!("cargo:rerun-if-changed={}", grammar.display())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_build_emits_rerun_instruction_when_requested() {
        // The instruction is emitted only on request (the CLI runs with it
        // off, build.rs with it on by default).
        let dir = temp_dir("regen");
        let grammar = write_grammar(&dir, "calc.par", GRAMMAR);
        let request = BuildRequest {
            grammar: grammar.clone(),
            parser_out: dir.join("parser.rs"),
            cargo_integration: true,
            ..Default::default()
        };
        let outcome = build(&request).expect("build with cargo integration");
        // The grammar hash stays available as outcome metadata; generated
        // files no longer embed a provenance marker.
        assert_eq!(outcome.grammar_hash.len(), 16);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
