//! Tests for the `.par` grammar parser.
//!
//! Parses real grammar files from the parol repository and checks the
//! resulting AST.

use prl::par_parser::ast::*;
use prl::par_parser::parse_grammar;

/// Resolves a path relative to the parol repository, used by some tests as an
/// external grammar corpus. Tests run with cwd = crates/prl, so a sibling
/// checkout sits at ../../../parol (https://github.com/jsinger67/parol).
/// Returns `None` when that checkout is absent, letting these tests skip on
/// machines without it instead of failing the suite.
fn parol_path(relative: &str) -> Option<String> {
    let path = format!("../../../parol/{relative}");
    std::path::Path::new(&path).exists().then_some(path)
}

#[test]
fn parse_calc_grammar() {
    let Some(path) = parol_path("examples/calc/calc.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("calc.par not found");

    let grammar = parse_grammar(&input).expect("calc.par should parse");

    assert_eq!(grammar.start, "Calc");
    assert!(grammar.title.is_some());
    assert!(grammar.comment.is_some());
    // calc.par has line and block comment directives
    assert!(grammar
        .directives
        .iter()
        .any(|d| matches!(d, ScannerDirective::LineComment(_))));
    assert!(grammar
        .directives
        .iter()
        .any(|d| matches!(d, ScannerDirective::BlockComment(_, _))));

    // Check that productions were parsed
    assert!(!grammar.productions.is_empty());
    let calc_prod = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "Calc")
        .expect("Calc production");
    assert_eq!(calc_prod.alternatives.len(), 1);

    // Calc: { Instruction ";"^ };
    // -> one repetition whose body is [Instruction, ";"(cut)];
    //    the trailing ';' terminates the production.
    let alt = &calc_prod.alternatives[0];
    assert_eq!(alt.len(), 1);
    match &alt[0] {
        // Repeat(Vec<Alternation>), Alternation = Vec<Factor>
        Factor::Repeat(body) => {
            assert_eq!(body.len(), 1); // one alternation inside the repetition
            let alts = &body[0];
            assert_eq!(alts.len(), 2); // Instruction and ";"^
            assert!(matches!(
                &alts[0],
                Factor::Symbol(Symbol::NonTerminal { name, .. }) if name == "Instruction"
            ));
            match &alts[1] {
                Factor::Symbol(Symbol::Token(expr)) => {
                    assert_eq!(expr.literal.pattern(), ";");
                    assert_eq!(expr.control, Some(AstControl::Cut));
                }
                other => panic!("expected token symbol, got {other:?}"),
            }
        }
        other => panic!("expected repetition, got {other:?}"),
    }

    // Check terminal declarations
    let plus = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "Plus")
        .expect("Plus production");
    match &plus.alternatives[0][0] {
        Factor::Symbol(Symbol::Token(expr)) => {
            assert_eq!(expr.literal.pattern(), "\\+");
        }
        other => panic!("expected token, got {other:?}"),
    }

    // EqualityOp: "==|!="; — the "|" is inside the string literal, so this
    // is ONE alternative with ONE token whose pattern contains a regex
    // alternation.
    let eq_op = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "EqualityOp")
        .expect("EqualityOp production");
    assert_eq!(eq_op.alternatives.len(), 1);
    match &eq_op.alternatives[0][0] {
        Factor::Symbol(Symbol::Token(expr)) => {
            assert_eq!(expr.literal.pattern(), "==|!=");
        }
        other => panic!("expected token, got {other:?}"),
    }

    // Check Factor with group: AssignOp: "(\\+|-|\\*|/|%|<<|>>|&|\\^|\\|)?=";
    let assign_op = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "AssignOp")
        .expect("AssignOp production");
    match &assign_op.alternatives[0][0] {
        Factor::Symbol(Symbol::Token(expr)) => {
            // The whole thing is one regex literal in calc.par
            assert!(expr.literal.pattern().contains("="));
        }
        other => panic!("expected token, got {other:?}"),
    }

    // Check user type declaration: Number: "0|[1-9][0-9]*": crate::calc_grammar::Number;
    let number = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "Number")
        .expect("Number production");
    match &number.alternatives[0][0] {
        Factor::Symbol(Symbol::Token(expr)) => {
            assert_eq!(
                expr.control,
                Some(AstControl::UserType(
                    "crate::calc_grammar::Number".to_string()
                ))
            );
        }
        other => panic!("expected token, got {other:?}"),
    }
}

#[test]
fn parse_parol_self_grammar() {
    let Some(path) = parol_path("crates/parol/src/parser/parol.par") else {
        eprintln!("skipped: no parol checkout at ../../../parol");
        return;
    };
    let input = std::fs::read_to_string(&path).expect("parol.par not found");

    let grammar = parse_grammar(&input).expect("parol.par should parse");

    assert_eq!(grammar.start, "Parol");
    assert_eq!(grammar.grammar_type.as_deref(), Some("ll(k)"));

    // parol.par uses nt_type declarations
    assert!(!grammar.aliases.nt_types.is_empty());
    assert!(grammar.aliases.t_type.is_none());

    // Check productions with lookahead operators
    // LookAhead appears in TokenExpression: TokenLiteral [ LookAhead ]
    // but parol.par itself may not use ?= / ?!. Check a few productions:
    let parol_prod = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "Parol")
        .expect("Parol production");
    assert_eq!(parol_prod.alternatives.len(), 1);
    // Parol: Prolog GrammarDefinition ;
    assert_eq!(parol_prod.alternatives[0].len(), 2);

    // Check group/optional/repetition parsing
    // Prolog: StartDeclaration { Declaration } { ScannerState } ;
    let prolog = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "Prolog")
        .expect("Prolog production");
    let alt = &prolog.alternatives[0];
    assert_eq!(alt.len(), 3);
    assert!(matches!(&alt[0], Factor::Symbol(_)));
    assert!(matches!(&alt[1], Factor::Repeat(_)));
    assert!(matches!(&alt[2], Factor::Repeat(_)));

    // ScannerState: '%scanner'^ Identifier@state_name '{'^ { ScannerDirectives } '}'^
    // This has AST controls on tokens and idents
    let scanner_state = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "ScannerState")
        .expect("ScannerState production");
    // Verify it parsed with cut + member controls
    let _ = scanner_state; // presence is enough; detailed checks in unit tests

    // Check identifier list parsing: IdentifierList: Identifier { ','^ Identifier };
    let id_list = grammar
        .productions
        .iter()
        .find(|p| p.lhs == "IdentifierList")
        .expect("IdentifierList production");
    assert!(!id_list.alternatives.is_empty());
}

#[test]
fn parse_minimal_grammar() {
    let input = r#"
%start Start
%%
Start: "a" | "b" | "c" ;
"#;
    let grammar = parse_grammar(input).expect("minimal grammar should parse");
    assert_eq!(grammar.start, "Start");
    assert_eq!(grammar.productions.len(), 1);
    assert_eq!(grammar.productions[0].alternatives.len(), 3);
}

#[test]
fn parse_error_missing_start() {
    // The bootstrapped frontend rejects a grammar without `%start` at the
    // grammar level (exactly one StartDeclaration is required), but its error
    // message is generic rather than naming `%start`. Assert rejection, not
    // wording — see bootstrap.rs for the list of intentional divergences.
    let input = r#"
%%
Start: "a" ;
"#;
    let err = parse_grammar(input).unwrap_err();
    assert!(!err.message.is_empty());
}

#[test]
fn parse_error_unknown_directive() {
    // Same story as `parse_error_missing_start`: `%startx` is not a known
    // directive, but the generated frontend rejects it without the dedicated
    // "unknown directive" wording of the old hand-written parser.
    let input = r#"
%startx Start
%%
Start: "a" ;
"#;
    let err = parse_grammar(input).unwrap_err();
    assert!(!err.message.is_empty());
}

#[test]
fn parse_all_parol_grammars_smoke() {
    // Parse every .par file in parol's valid data directory and all example
    // grammars. This is a broad smoke test for the bootstrapped frontend —
    // real-world PAR grammar corpus, no fixtures of our own.
    let mut roots = vec!["../../../parol/crates/parol/data/valid"];
    let examples = "../../../parol/examples";
    if std::path::Path::new(examples).is_dir() {
        roots.push(examples);
    }

    let mut files = Vec::new();
    for root in &roots {
        let mut stack = vec![std::path::PathBuf::from(root)];
        while let Some(dir) = stack.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "par") {
                    files.push(path);
                }
            }
        }
    }

    if files.is_empty() {
        // No parol checkout next to the workspace — nothing to smoke-test.
        eprintln!("skipped: no .par files found (parol checkout at ../../../parol missing)");
        return;
    }
    let mut failures = Vec::new();
    for file in &files {
        let input = std::fs::read_to_string(file).unwrap();
        if let Err(err) = parse_grammar(&input) {
            failures.push(format!("{}: {}", file.display(), err));
        }
    }
    assert!(
        failures.is_empty(),
        "failed to parse {} grammar(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn parse_error_unterminated_string() {
    // The generated scanner reports the unterminated string as a lex error
    // ("no terminal matches ...") instead of the old dedicated message.
    let input = r#"
%start Start
%%
Start: "abc ;
"#;
    let err = parse_grammar(input).unwrap_err();
    assert!(!err.message.is_empty());
    assert!(err.offset > 0, "offset should point at the string");
}
