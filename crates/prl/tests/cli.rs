//! Integration test for the `prl` CLI: grammar file in, parser source out.

use std::path::Path;
use std::process::Command;

const GRAMMAR: &str = "%start S\n%%\nS: Num '+' S | Num;\nNum: /[0-9]+/;\n";

/// Runs the CLI binary on a grammar file and returns the generated source.
fn run_cli(dir: &Path) -> String {
    let grammar_path = dir.join("test.par");
    std::fs::write(&grammar_path, GRAMMAR).expect("write grammar");
    let parser_path = dir.join("test_parser.rs");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args([
            "-f",
            grammar_path.to_str().unwrap(),
            "-p",
            parser_path.to_str().unwrap(),
        ])
        .output()
        .expect("run prl CLI");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    std::fs::read_to_string(&parser_path).expect("read generated parser")
}

#[test]
fn cli_generates_parser_source() {
    let dir = std::env::temp_dir().join("prl_cli_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let source = run_cli(&dir);

    // The generated file is complete and self-contained.
    assert!(source.contains("pub fn classify(c: char) -> u32"));
    assert!(source.contains("static SCANNER_DFA_0: ScannerDfa"));
    assert!(source.contains("static LOOKAHEAD_AUTOMATA: &[RtLookaheadDFA] = &["));
    assert!(source.contains("pub struct Parser"));
    assert_eq!(source.matches("RtProduction {").count(), 3);

    // Without `-p` the grammar is only checked: no parser file is written
    // (no default-named output either).
    let check_path = dir.join("another.par");
    std::fs::write(&check_path, GRAMMAR).expect("write second grammar");
    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", "another.par"])
        .current_dir(&dir)
        .output()
        .expect("run prl CLI without -p");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("checked successfully"), "{stdout}");
    // The check-only summary names the grammar type too, with the maximum
    // lookahead actually determined in place of `k` (this grammar needs 2).
    assert!(stdout.contains("(3 productions, LL(2) parser)"), "{stdout}");
    assert!(!dir.join("another_parser.rs").exists());

    // An invalid grammar still fails in check mode.
    std::fs::write(dir.join("broken.par"), "this is not a grammar at all\n")
        .expect("write broken grammar");
    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", "broken.par"])
        .current_dir(&dir)
        .output()
        .expect("run prl CLI on broken grammar");
    assert!(!output.status.success());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_writes_expanded_grammar() {
    let dir = std::env::temp_dir().join("prl_cli_expanded_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let grammar_path = dir.join("test.par");
    std::fs::write(&grammar_path, GRAMMAR).expect("write grammar");
    let parser_path = dir.join("test_parser.rs");
    let expanded_path = dir.join("test-exp.par");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args([
            "-f",
            grammar_path.to_str().unwrap(),
            "-p",
            parser_path.to_str().unwrap(),
            "-e",
            expanded_path.to_str().unwrap(),
            "--no-rustfmt",
        ])
        .output()
        .expect("run prl CLI with -e");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // The expanded grammar is the transformed form: index comments reference
    // production positions that only exist there. The source's two `S`
    // alternatives (plus `Num`) become three indexed productions.
    let expanded = std::fs::read_to_string(&expanded_path).expect("read expanded grammar");
    assert!(expanded.starts_with("%start S\n"), "{expanded}");
    for i in 0..3 {
        assert!(
            expanded.contains(&format!("/* {i} */")),
            "index comment {i} missing: {expanded}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_bakes_max_parsing_depth_into_parser() {
    let dir = std::env::temp_dir().join("prl_cli_depth_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let grammar_path = dir.join("test.par");
    std::fs::write(&grammar_path, GRAMMAR).expect("write grammar");
    let parser_path = dir.join("test_parser.rs");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args([
            "-f",
            grammar_path.to_str().unwrap(),
            "-p",
            parser_path.to_str().unwrap(),
            "--max-parsing-depth",
            "1500",
            "--no-rustfmt",
        ])
        .output()
        .expect("run prl CLI with depth limit");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let source = std::fs::read_to_string(&parser_path).expect("read generated parser");
    assert!(
        source.contains("Some(1500), // max_parsing_depth"),
        "{source}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_generates_lalr_parser() {
    let dir = std::env::temp_dir().join("prl_cli_lalr_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let grammar_path = dir.join("test.par");
    std::fs::write(&grammar_path, GRAMMAR).expect("write grammar");
    let parser_path = dir.join("lalr_parser.rs");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args([
            "-f",
            grammar_path.to_str().unwrap(),
            "-p",
            parser_path.to_str().unwrap(),
            "-g",
            "LALR(1)",
        ])
        .output()
        .expect("run prl CLI with -g");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("LALR(1) parser"),
        "summary should name the LALR(1) kind"
    );

    let source = std::fs::read_to_string(&parser_path).expect("read LALR parser");
    assert!(source.contains("static PARSE_TABLE: LRParseTable"));
    assert!(source.contains("LRParser::new"));
    // The LALR kind emits no LL(k) lookahead tables.
    assert!(!source.contains("LOOKAHEAD_AUTOMATA"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_reports_missing_grammar() {
    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", "does_not_exist.par"])
        .output()
        .expect("run prl CLI");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot read grammar"));
}

#[test]
fn cli_generates_grammar_trait() {
    let dir = std::env::temp_dir().join("prl_cli_trait_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let grammar_path = dir.join("test.par");
    std::fs::write(
        &grammar_path,
        "%start Calc\n%nt_type Number = i64\n%%\nCalc: Number;\nNumber: /[0-9]+/;\n",
    )
    .expect("write grammar");

    let run = |trait_name: Option<&str>| -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_prl"));
        cmd.args(["-f", grammar_path.to_str().unwrap()])
            .args(["-p", dir.join("test_parser.rs").to_str().unwrap()])
            .args(["-a", dir.join("test_trait.rs").to_str().unwrap()]);
        if let Some(name) = trait_name {
            cmd.arg("-t").arg(name);
        }
        let output = cmd.output().expect("run prl CLI");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::read_to_string(dir.join("test_trait.rs")).expect("read trait file")
    };

    // Default trait base name: PascalCase of the grammar stem ("test" → Test).
    let source = run(None);
    assert!(source.contains("pub trait TestGrammarTrait"));
    assert!(source.contains("TestGrammarAuto"));

    // Explicit -t overrides the base name.
    let source = run(Some("Expr"));
    assert!(source.contains("pub trait ExprGrammarTrait"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_new_scaffolds_a_project() {
    let dir = std::env::temp_dir().join("prl_cli_test_new");
    let _ = std::fs::remove_dir_all(&dir);

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args([
            "new",
            "--path",
            dir.to_str().unwrap(),
            "--bin",
            "--name",
            "demo",
        ])
        .output()
        .expect("run prl new");

    assert!(
        output.status.success(),
        "prl new failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    for file in [
        "Cargo.toml",
        "build.rs",
        "demo.par",
        "src/main.rs",
        // The scaffold pre-generates the parser and trait sources, so the
        // fresh project already passes `cargo fmt --check` out of the box.
        "src/demo_parser.rs",
        "src/demo_grammar_trait.rs",
    ] {
        assert!(dir.join(file).exists(), "missing scaffolded file {file}");
    }

    let cargo_toml = std::fs::read_to_string(dir.join("Cargo.toml")).expect("read Cargo.toml");
    assert!(cargo_toml.contains("prl_runtime"), "runtime dep missing");
    assert!(cargo_toml.contains("prl"), "generator build-dep missing");

    // The scaffolded binary reads its input from a file passed as the first
    // argument.
    let main_rs = std::fs::read_to_string(dir.join("src/main.rs")).expect("read main.rs");
    assert!(
        main_rs.contains("std::env::args"),
        "argument handling missing"
    );

    // The fresh scaffold passes `cargo fmt --check` out of the box (only
    // meaningful where a rustfmt binary exists).
    if Command::new("rustfmt").arg("--version").status().is_ok() {
        let status = Command::new("rustfmt")
            .args([
                "--edition",
                "2021",
                "--check",
                dir.join("build.rs").to_str().unwrap(),
                dir.join("src/main.rs").to_str().unwrap(),
            ])
            .output()
            .expect("run rustfmt --check");
        assert!(
            status.status.success(),
            "scaffolded sources are not rustfmt-clean: {}",
            String::from_utf8_lossy(&status.stdout)
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_reports_grammar_errors() {
    let dir = std::env::temp_dir().join("prl_cli_test_err");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("broken.par");
    std::fs::write(&path, "not a grammar at all").expect("write broken grammar");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", path.to_str().unwrap()])
        .output()
        .expect("run prl CLI on broken grammar");

    assert!(!output.status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_check_reports_lalr_grammar_type() {
    let dir = std::env::temp_dir().join("prl_cli_check_lalr");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // A grammar that declares itself LALR(1): checking it must report the
    // type — without determining any lookahead, which LALR has no notion of.
    let path = dir.join("lalr.par");
    std::fs::write(
        &path,
        "%start S\n%grammar_type 'LALR(1)'\n%%\nS: 'a' 'b' | 'c';\n",
    )
    .expect("write grammar");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", path.to_str().unwrap()])
        .output()
        .expect("run prl CLI in check mode");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("LALR(1) parser (per %grammar_type)"),
        "{stdout}"
    );
    // The check additionally validates the declared type by building the
    // parse table up front, and reports the conflict total in the summary
    // itself — the LALR analogue of the determined k on LL(k).
    assert!(stdout.contains("LALR(1) parse table"), "{stdout}");
    assert!(stdout.contains(", no conflicts"), "{stdout}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_grammar_type_flag_overrides_and_validates() {
    let dir = std::env::temp_dir().join("prl_cli_gflag");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // A grammar without a %grammar_type declaration defaults to LL(k); `-g`
    // overrides that in check-only mode too, so the LALR path gets validated.
    let path = dir.join("plain.par");
    std::fs::write(&path, "%start S\n%%\nS: 'a' | 'b';\n").expect("write grammar");

    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", path.to_str().unwrap(), "-g", "LALR(1)"])
        .output()
        .expect("run prl CLI with -g in check mode");

    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("LALR(1) parser"), "{stdout}");
    // No directive declared the type, so no "(per %grammar_type)" annotation.
    assert!(!stdout.contains("per %grammar_type"), "{stdout}");

    // An unknown type fails cleanly and lists what is expected.
    let output = Command::new(env!("CARGO_BIN_EXE_prl"))
        .args(["-f", path.to_str().unwrap(), "-g", "wat"])
        .output()
        .expect("run prl CLI with invalid -g");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unsupported grammar type 'wat'"),
        "{stderr}"
    );
    assert!(stderr.contains("LL(k)"), "{stderr}");

    let _ = std::fs::remove_dir_all(&dir);
}
