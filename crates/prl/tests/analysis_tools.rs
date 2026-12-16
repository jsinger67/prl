//! End-to-end tests for the analysis subcommands (`first`, `follow`,
//! `decidable`, `conflicts`): they run the built `prl` binary against small
//! fixture grammars and check stdout, stderr and exit codes.

use anyhow::{Context, Result};
use std::process::{Command, Output};

/// The example calculator grammar shipped in this repo.
fn calc_grammar() -> String {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .join("../../examples/calc/calc.par")
        .to_str()
        .unwrap()
        .to_owned()
}

/// A grammar that is not LL(k) at any k: both `S` productions derive the same
/// terminal sequence ("a e"), so no lookahead separates them. The terminals
/// `B`/`C`/`D` are named after their declaring non-terminals (parol's primary
/// non-terminal convention), which shows up in the dump output.
const AMBIGUOUS_GRAMMAR: &str = r#"%start S
%%
S: "a" B;
S: "a" C;
B: D;
C: D;
D: "e";
"#;

fn run(args: &[&str]) -> Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(args)
        .output()
        .context("failed to spawn prl binary")
}

/// Run `prl` with an inline grammar written to a temp file under the system
/// temp directory. `subcmd` is the analysis subcommand; extra flags follow it.
fn run_inline(grammar: &str, tag: &str, subcmd: &str, extra: &[&str]) -> Result<Output> {
    let path = std::env::temp_dir()
        .join(format!("prl-test-{tag}-{}", std::process::id()))
        .with_extension("par");
    std::fs::write(&path, grammar).context("cannot write fixture grammar")?;

    let mut argv = vec![subcmd];
    argv.push("-f");
    argv.push(path.to_str().expect("fixture path is UTF-8"));
    argv.extend_from_slice(extra);
    let result = run(&argv);

    std::fs::remove_file(&path).ok();
    result
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn first_dump_lists_sets_per_non_terminal() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["first", "-f", &calc, "-k", "1"])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("Per production:"));
    assert!(stdout.contains("Per non-terminal:"));
    // Calc starts with a Number; the repetition helper's first terminal is
    // shown with its generated display name, quoted like the parser embeds it.
    assert!(stdout.contains("Calc: {[Number]}"), "{stdout}");
    assert!(stdout.contains("CalcList: {[ε], ['+']}"), "{stdout}");
    Ok(())
}

#[test]
fn follow_dump_uses_readable_terminal_names() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["follow", "-f", &calc, "-k", "2"])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // Inline terminals are named like the generated parser embeds them.
    assert!(
        stdout.contains("Term: {['+'], [$], ['+', Number]}"),
        "{stdout}"
    );
    // No empty-name artefacts (`, ...`) from unnamed terminals.
    assert!(!stdout.contains("[,"), "{stdout}");
    Ok(())
}

#[test]
fn decidable_reports_ll1_for_calc() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["decidable", "-f", &calc])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("CalcList: k=1"), "{stdout}");
    assert!(stdout.contains("Grammar is LL(1)"), "{stdout}");
    Ok(())
}

#[test]
fn decidable_rejects_ambiguous_grammar_with_hint() -> Result<()> {
    let out = run_inline(AMBIGUOUS_GRAMMAR, "decidable-fail", "decidable", &[])?;
    assert!(!out.status.success(), "ambiguous grammar must fail");
    let stderr = stderr_of(&out);
    assert!(stderr.contains("maximum lookahead"), "{stderr}");
    // The error points the user at the detailed tool.
    assert!(stderr.contains("prl conflicts"), "{stderr}");
    Ok(())
}

#[test]
fn decidable_rejects_lalr_grammars() -> Result<()> {
    let grammar = "%start S\n%grammar_type 'LALR(1)'\n%%\nS: \"a\" | \"b\";\n";
    let out = run_inline(grammar, "decidable-lalr", "decidable", &[])?;
    assert!(!out.status.success());
    assert!(stderr_of(&out).contains("only LL grammars"));
    Ok(())
}

#[test]
fn conflicts_reports_overlapping_production_pairs() -> Result<()> {
    let out = run_inline(AMBIGUOUS_GRAMMAR, "conflicts", "conflicts", &[])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(
        stdout.contains("Conflicts for non-terminal 'S':"),
        "{stdout}"
    );
    // Both overlapping productions are listed with their tuple sets and the
    // intersection.
    assert!(stdout.contains("∩:"), "{stdout}");
    Ok(())
}

#[test]
fn conflicts_on_decidable_grammar_says_none() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["conflicts", "-f", &calc])?;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("No conflicts found"));
    Ok(())
}

#[test]
fn lookahead_out_of_range_is_rejected() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["first", "-f", &calc, "-k", "0"])?;
    assert!(!out.status.success());
    assert!(stderr_of(&out).contains("lookahead -k must be in 1..=10"));

    let out = run(&["decidable", "-f", &calc, "-k", "11"])?;
    assert!(!out.status.success());
    assert!(stderr_of(&out).contains("lookahead -k must be in 1..=10"));
    Ok(())
}
