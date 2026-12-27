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
    // An instruction starts with a number or an identifier (or the
    // negation/parenthesis prefixes of an expression); the repetition helper
    // carries the empty case because each instruction is terminated by ";".
    assert!(
        stdout.contains("Instruction: {[Minus], [\\(], [Number], [Id]}"),
        "{stdout}"
    );
    assert!(stdout.contains("CalcList: {[ε],"), "{stdout}");
    Ok(())
}

#[test]
fn follow_dump_uses_readable_terminal_names() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["follow", "-f", &calc, "-k", "2"])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // An instruction is always terminated by the statement separator.
    assert!(
        stdout.contains("Id: {[;], [EqualityOp], [AssignOp]"),
        "{stdout}"
    );
    // Named operator terminals (primary non-terminal convention) show up
    // under their grammar names, not as raw patterns.
    assert!(stdout.contains("[AssignOp]"), "{stdout}");
    // No empty-name artefacts (`, ...`) from unnamed terminals.
    assert!(!stdout.contains("[,"), "{stdout}");
    Ok(())
}

#[test]
fn decidable_reports_ll2_for_calc() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["decidable", "-f", &calc])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // Distinguishing an assignment (`id = ...`) from a bare expression needs
    // two tokens: the identifier alone does not settle the choice.
    assert!(stdout.contains("Instruction: k=2"), "{stdout}");
    // The list auxiliaries, by contrast, are settled by a single separator.
    assert!(stdout.contains("CalcList: k=1"), "{stdout}");
    assert!(stdout.contains("Grammar is LL(2)"), "{stdout}");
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
    let stderr = stderr_of(&out);
    assert!(stderr.contains("LALR(1) grammar per its %grammar_type directive"));
    assert!(stderr.contains("`decidable`"));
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

// ---------------------------------------------------------------------------
// stage 2: calculate-k-tuples / format / left-recursions / left-factor
// ---------------------------------------------------------------------------

#[test]
fn calculate_k_tuples_lists_production_and_set() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["calculate-k-tuples", "-f", &calc, "-k", "2"])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // One production line (rendered like a PAR production) per k-tuple set.
    // The instruction-list repetition keeps the clipped separator in its
    // rendered form, matching `prl format`.
    assert!(
        stdout.contains(
            "CalcList /* Vec<T>::Push */: Instruction \";\"^ /* Clipped */ CalcList;"
        ),
        "{stdout}"
    );
    // The set line follows on the next, indented by four spaces.
    assert!(stdout.contains("\n    {"), "{stdout}");
    Ok(())
}

#[test]
fn calculate_k_tuples_rejects_lalr_grammars() -> Result<()> {
    let grammar = "%start S\n%grammar_type 'LALR(1)'\n%%\nS: \"a\" | \"b\";\n";
    let out = run_inline(grammar, "ktuples-lalr", "calculate-k-tuples", &[])?;
    assert!(!out.status.success());
    let stderr = stderr_of(&out);
    assert!(stderr.contains("LALR(1) grammar per its %grammar_type directive"));
    assert!(stderr.contains("`calculate-k-tuples`"));
    Ok(())
}

#[test]
fn format_normalizes_calc_grammar() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["format", "-f", &calc])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // Transformed form: flattened auxiliary productions with provenance and
    // index comments.
    assert!(stdout.starts_with("%start Calc\n"), "{stdout}");
    assert!(
        stdout.contains(
            "CalcList /* Vec<T>::Push */: Instruction \";\"^ /* Clipped */ CalcList;"
        ),
        "{stdout}"
    );
    assert!(stdout.contains("CalcList /* Vec<T>::New */: ;"));
    // Non-terminals with several alternatives render one line each.
    assert!(stdout.contains("Instruction: Assignment;"), "{stdout}");
    assert!(stdout.contains("Instruction: LogicalOr;"), "{stdout}");
    // Every transformed production carries an index comment (padded to
    // align, so match the shape rather than a fixed width).
    assert!(
        stdout.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("/*") && trimmed.contains("*/ ")
        }),
        "index comments missing"
    );
    Ok(())
}

#[test]
fn format_round_trips_through_reparse() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["format", "-f", &calc])?;
    assert!(out.status.success());
    let formatted = stdout_of(&out);

    // Write the formatted grammar and re-analyze it: if the round trip were
    // broken, this would fail to parse or produce fewer productions. The
    // calc grammar is LL(2), so the check runs at k=2.
    let path = std::env::temp_dir()
        .join(format!("prl-test-format-roundtrip-{}", std::process::id()))
        .with_extension("par");
    std::fs::write(&path, &formatted)?;
    let out2 = run(&["decidable", "-f", path.to_str().unwrap(), "-k", "2"])?;
    std::fs::remove_file(&path).ok();
    assert!(out2.status.success());
    let stdout = stdout_of(&out2);
    assert!(stdout.contains("Grammar is LL(2)"), "{stdout}");
    Ok(())
}

#[test]
fn left_recursions_reports_none_for_calc() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["left-recursions", "-f", &calc])?;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("No left recursions found!"));
    Ok(())
}

#[test]
fn left_recursions_finds_recursive_non_terminals() -> Result<()> {
    let grammar = "%start A\n%%\nA: B \"r\";\nB: C \"d\";\nC: A \"t\";\n";
    let out = run_inline(grammar, "left-rec", "left-recursions", &[])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(
        stdout.contains("Found 3 left recursive non-terminals:"),
        "{stdout}"
    );
    for name in ["A", "B", "C"] {
        assert!(
            stdout.lines().any(|l| l.trim() == name),
            "{name} missing from {stdout}"
        );
    }
    Ok(())
}

#[test]
fn left_factor_rewrites_shared_prefix_grammar() -> Result<()> {
    let grammar = "%start E\n%%\nE: E \"+\" T | E \"-\" T;\nT: \"x\" | \"y\";\n";
    let out = run_inline(grammar, "left-factor", "left-factor", &[])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    // Parity with parol's output for this grammar (verified manually):
    assert!(stdout.contains("/* 0 */ E: E ESuffix;"), "{stdout}");
    assert!(stdout.contains("ESuffix: \"+\" T;"));
    assert!(stdout.contains("ESuffix: \"-\" T;"));
    Ok(())
}

#[test]
fn left_factor_writes_output_file() -> Result<()> {
    let grammar = "%start E\n%%\nE: E \"+\" T | E \"-\" T;\nT: \"x\" | \"y\";\n";
    let path = std::env::temp_dir()
        .join(format!("prl-test-lf-out-{}", std::process::id()))
        .with_extension("par");
    let out = run_inline(
        grammar,
        "left-factor-o",
        "left-factor",
        &["-o", path.to_str().unwrap()],
    )?;
    assert!(out.status.success());
    // stdout stays empty when writing to a file.
    assert!(stdout_of(&out).is_empty(), "expected empty stdout");
    let written = std::fs::read_to_string(&path)?;
    std::fs::remove_file(&path).ok();
    assert!(written.contains("E: E ESuffix;"), "{written}");
    Ok(())
}

#[test]
fn left_factor_rejects_lalr_grammars() -> Result<()> {
    let grammar = "%start S\n%grammar_type 'LALR(1)'\n%%\nS: \"a\" | \"b\";\n";
    let out = run_inline(grammar, "lf-lalr", "left-factor", &[])?;
    assert!(!out.status.success());
    let stderr = stderr_of(&out);
    assert!(stderr.contains("LALR(1) grammar per its %grammar_type directive"));
    assert!(stderr.contains("`left-factor`"));
    Ok(())
}

#[test]
fn conflicts_rejects_lalr_grammars() -> Result<()> {
    let grammar = "%start S\n%grammar_type 'LALR(1)'\n%%\nS: \"a\" | \"b\";\n";
    let out = run_inline(grammar, "conflicts-lalr", "conflicts", &[])?;
    assert!(!out.status.success());
    let stderr = stderr_of(&out);
    assert!(stderr.contains("LALR(1) grammar per its %grammar_type directive"));
    assert!(stderr.contains("`conflicts`"));
    Ok(())
}

// ---------------------------------------------------------------------------
// productivity
// ---------------------------------------------------------------------------

#[test]
fn productivity_reports_none_for_terminal_grammar() -> Result<()> {
    let calc = calc_grammar();
    let out = run(&["productivity", "-f", &calc])?;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("No non-productive non-terminals found!"));
    Ok(())
}

#[test]
fn productivity_finds_dead_cycles() -> Result<()> {
    let grammar = "%start S\n%%\nS: T; T: U; U: T;\n";
    let out = run_inline(grammar, "productivity", "productivity", &[])?;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("Non-productive non-terminals:"), "{stdout}");
    // S hangs off the dead cycle, so all three are reported.
    for name in ["S", "T", "U"] {
        assert!(
            stdout.lines().any(|l| l.trim() == name),
            "{name} missing from {stdout}"
        );
    }
    Ok(())
}

#[test]
fn productivity_treats_terminal_only_alternatives_as_productive() -> Result<()> {
    // Left-recursive expression rule: productive via the `"a"` alternative.
    let grammar = "%start E\n%%\nE: E \"+\" T | \"a\"; T: \"x\";\n";
    let out = run_inline(grammar, "productivity-alt", "productivity", &[])?;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("No non-productive non-terminals found!"));
    Ok(())
}
