//! Example: a [Conventional Commits](https://www.conventionalcommits.org)
//! parser generated with prl.
//!
//! The grammar (`../conventional_commits.par`) parses the header strictly —
//! type, optional scope, optional breaking-change marker, colon, subject —
//! and captures every following line as a single token. This binary then
//! classifies those lines into body and footers and validates the commit.
//! One file is parsed as one commit message:
//!
//! ```sh
//! cargo run -p prl-example-conventional-commits -- testdata/commit.txt
//! ```
//!
//! Options:
//!
//! - `--tree` also prints the raw parse tree,
//! - `--svg <FILE>` renders the parse tree as an SVG file instead.
//!
//! Regenerate `parser.rs` / `grammar_trait.rs` after editing the grammar:
//!
//! ```sh
//! cargo run -p prl --bin prl -- \
//!     -f conventional_commits.par \
//!     -p src/parser.rs \
//!     -a src/grammar_trait.rs
//! ```

mod grammar_trait;
mod parser;

use grammar_trait::{Commit, ConventionalCommitsGrammarAuto, ConventionalCommitsGrammarTrait};
use prl_layout::Layouter;
use prl_runtime::errors::{ParserError, Result};

/// A parsed Conventional Commits message.
#[derive(Debug, Default)]
pub struct CommitMessage {
    /// The commit type word (lowercased for the summary rendering).
    pub commit_type: String,
    pub scope: Option<String>,
    /// Breaking change — either the `!` marker in the header or a
    /// `BREAKING CHANGE:` footer line.
    pub breaking: bool,
    pub subject: String,
    /// Free-form body lines (blank lines are dropped by the scanner).
    pub body: Vec<String>,
    /// Footer lines of the form `token: value`, e.g. `Refs: #123`.
    pub footers: Vec<(String, String)>,
    /// Non-fatal findings collected during validation.
    pub warnings: Vec<String>,
}

/// The conventional types known to https://www.conventionalcommits.org.
/// Unknown types produce a warning instead of an error, so the example tool
/// stays usable with project-specific type sets.
const KNOWN_TYPES: &[&str] = &[
    "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "revert", "style", "test",
];

/// Footer line `BREAKING CHANGE: <description>` (the spec's alternate way to
/// mark a breaking change); returns the description in that case.
const BREAKING_FOOTER: &str = "BREAKING CHANGE";

impl CommitMessage {
    /// One-line summary, e.g. `feat(auth)!: drop session support`. The `!`
    /// marker sits right after the type or its scope, per the spec.
    fn render(&self) -> String {
        let scope_part = match &self.scope {
            Some(scope) => format!("({scope})"),
            None => String::new(),
        };
        let bang = if self.breaking { "!" } else { "" };
        format!("{}{scope_part}{bang}: {}", self.commit_type, self.subject)
    }
}

/// Splits a footer line `token: value`. Returns `None` for lines that do not
/// have that shape (they are treated as body text instead).
fn split_footer(line: &str) -> Option<(String, String)> {
    let (token, rest) = line.split_once(':')?;
    if token.is_empty()
        || !token
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    Some((token.trim().to_string(), rest.trim().to_string()))
}

#[derive(Default)]
struct Collector {
    message: Option<CommitMessage>,
}

impl<'t> ConventionalCommitsGrammarTrait<'t> for Collector {
    /// Called once per parsed commit — assemble and validate the message.
    fn commit(&mut self, arg: &Commit<'t>) -> Result<()> {
        let header = &arg.header;

        let mut message = CommitMessage {
            commit_type: header.r#type.word.text.to_lowercase(),
            scope: header
                .header_opt
                .as_ref()
                .map(|scope| scope.scope.word.text.to_string()),
            breaking: header.header_opt0.is_some(),
            subject: header.text.subject_text.text.trim().to_string(),
            body: vec![],
            footers: vec![],
            warnings: vec![],
        };

        // Validate the type against the known set — a warning, not an error.
        if !KNOWN_TYPES.contains(&message.commit_type.as_str()) {
            message.warnings.push(format!(
                "unknown commit type '{}'; known types are {}",
                message.commit_type,
                KNOWN_TYPES.join(", ")
            ));
        }

        // The spec requires a non-empty subject after the colon.
        if message.subject.is_empty() {
            return Err(ParserError::DataError(
                "empty commit subject (a description is required after ':')".to_string(),
            ));
        }

        // Classify every following line: BREAKING CHANGE footer, generic
        // `token: value` footer, or plain body text. Everything else is a
        // TODO for richer handling (e.g. multi-line footers).
        for item in &arg.commit_list {
            let line = item.body_line.subject_text.subject_text.text.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix(BREAKING_FOOTER) {
                message.breaking = true;
                let rest = rest.trim_start_matches(':').trim().to_string();
                message.footers.push((BREAKING_FOOTER.to_string(), rest));
                continue;
            }
            match split_footer(line) {
                Some(footer) => message.footers.push(footer),
                None => message.body.push(line.to_string()),
            }
        }

        self.message = Some(message);
        Ok(())
    }
}

fn main() -> Result<()> {
    // Arguments: `<FILE>` to parse, plus `--tree` / `--svg <FILE>`.
    let mut args = std::env::args().skip(1);
    let mut svg_path: Option<String> = None;
    let mut show_tree = false;
    let mut input: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--svg" => {
                svg_path = Some(args.next().ok_or_else(|| {
                    ParserError::DataError("--svg requires a file path".to_string())
                })?);
            }
            "--tree" => show_tree = true,
            other => input = Some(other.to_string()),
        }
    }
    let path = input.ok_or_else(|| {
        ParserError::DataError(
            "usage: prl-example-conventional-commits <FILE> [--svg|--tree]".to_string(),
        )
    })?;

    let contents = std::fs::read_to_string(&path)
        .map_err(|e| ParserError::DataError(format!("cannot read '{path}': {e}")))?;

    let mut collector = Collector::default();
    let mut adapter = ConventionalCommitsGrammarAuto::new(&mut collector);

    // Parsing errors get a friendlier face than the runtime's raw variants:
    // append the position where available and a one-line reminder of what a
    // valid commit looks like.
    let tree = match parser::Parser::new().parse(
        &contents,
        prl_runtime::location::FileName::from(path.as_str()),
        &mut adapter,
    ) {
        Ok(tree) => tree,
        Err(error) => {
            let at = match &error {
                ParserError::SyntaxError(se) => format!(" near {}", se.location),
                _ => String::new(),
            };
            eprintln!("'{path}' is not a valid Conventional Commits message{at}:");
            eprintln!("  {error}");
            eprintln!("expected something like: feat(auth)!: drop legacy session storage");
            std::process::exit(1);
        }
    };

    if show_tree {
        println!("Parse tree:");
        println!("{}", tree.render());
    }

    if let Some(svg) = svg_path {
        let layout = Layouter::new(&tree)
            .with_source(&contents) // leaves are labeled with scanned text
            .with_file_path(&svg)
            .embed()
            .map_err(|error| ParserError::DataError(error.to_string()))?;
        layout
            .write()
            .map_err(|error| ParserError::DataError(error.to_string()))?;
        println!("Parse tree written to '{svg}' (SVG).");
    }

    let Some(message) = collector.message else {
        // Unreachable unless the grammar changes: every parse ends with a
        // Commit hook invocation.
        return Err(ParserError::DataError("no commit parsed".to_string()));
    };

    println!("{}", message.render());
    if !message.body.is_empty() {
        println!("Body ({} lines):", message.body.len());
        for line in &message.body {
            println!("  {line}");
        }
    }
    if !message.footers.is_empty() {
        println!("Footers:");
        for (token, value) in &message.footers {
            println!("  {token}: {value}");
        }
    }
    for warning in &message.warnings {
        eprintln!("warning: {warning}");
    }

    Ok(())
}
