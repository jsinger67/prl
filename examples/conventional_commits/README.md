# Conventional Commits — prl example

A parser for [Conventional Commits](https://www.conventionalcommits.org) commit
messages, generated with `prl` (LL(1)). It parses the header strictly — type,
optional scope, optional breaking-change marker, colon, subject — captures every
following line as a single token, and then classifies those lines into body and
footers in semantic actions.

One file is parsed as one commit message:

```sh
cargo run -p prl-example-conventional-commits -- testdata/commit.txt
```

Output:

```text
feat(auth)!: drop legacy session storage
Body (1 lines):
  Sessions are now persisted in SQLite; the file-based store is gone.
Footers:
  Refs: #4711
  BREAKING CHANGE: the --legacy-sessions flag has been removed.
```

Unknown commit types produce a warning instead of an error, so the tool stays
usable with project-specific type sets (`KNOWN_TYPES` in `src/main.rs`).

Options:

- `--tree` also prints the raw parse tree;
- `--svg <FILE>` renders the parse tree as an SVG file (via `prl_layout`).

## The trick: one scanner state per line

A Conventional Commits message is a *multi-line* structure, but prl's scanner
skips whitespace and newlines by default — so the parser never sees line
breaks, and a body line cannot be distinguished from more subject text. A
naive fix (one regex per line) immediately runs into two problems:

1. A "rest of the line" terminal like `/[^\r\n]*/` would also match the header
   from its very first character — there is no way for a context-free scanner
   to know it is currently inside the subject.
2. Two overlapping regex terminals (`Word` for the type/scope, `SubjectText`
   for the line body) always resolve by longest-match/lowest-index tie-breaking,
   so whichever is declared first silently shadows the other — prl even rejects
   such a grammar up front ("terminal can never match").

The solution is to make the scanner *stateful* along the message structure. The
first `:` of the header triggers a state switch:

```par
%on Colon %enter SubjectLine

%scanner SubjectLine {
    // Nothing to tune: `SubjectText` absorbs each line's own separator, and
    // leftover newlines/whitespace would only be skipped anyway.
}

%%

Commit
    : Header { BodyLine }
    ;

Header
    : Word@type [ '('@scope_open Word@scope ')' ] [ '!'@breaking_mark ] Colon SubjectText@text
    ;

BodyLine
    : SubjectText;

SubjectText
    : <SubjectLine> /[^\r\n]*(\r?\n|\r)?/ ;
```

- Before the colon, the scanner is in its initial state and `Word` matches the
  type (and scope) token by token — the header is parsed structurally.
- Scanning the `:` switches into the `SubjectLine` scanner state. From then on
  only `SubjectText` competes: it greedily consumes one whole line *including
  its newline*, so every remaining line of the message arrives as a single,
  clean token — subject included, body and footers after it.
- The `<SubjectLine>` restriction on `SubjectText` is what keeps the two regex
  terminals from shadowing each other: outside that state `SubjectText` does not
  exist in the scanner DFA at all. (Terminals are restricted per state with the
  `<State1, State2>` prefix; states must be declared with `%scanner Name { }`.)
- Blank lines between header and body fall away for free: leftover newlines and
  spaces match the always-skipped whitespace terminal, so they never reach the
  parser.

The grammar therefore stays tiny and line-oriented, while all the semantics —
footer detection (`BREAKING CHANGE:` or `token: value`), the breaking-change
flag, validation — live in one place: the semantic actions in `src/main.rs`.
This pattern generalizes to any "first line is special, everything after it is
free-form" format (mail headers + body, front matter + content, …).

## Gotchas learned while writing this grammar

- **`/` inside a `.par` regex must be written `\/`.** An unescaped `/` ends the
  regex literal, even inside a character class — `[._/]` fails with a confusing
  "no terminal matches" error while `[._\/]` works.
- **Anchors (`^`, `$`) are not supported** in scanner patterns (matching scnr2).
  Line confinement is achieved with `[^...]` negated classes instead, as above.
- **Overlapping regex terminals need state restrictions** (`<State>` prefix),
  otherwise the generator refuses the grammar rather than picking a winner.
- **Comment directives must be declared** (`%line_comment "//"`) if the grammar
  uses `//` comments — otherwise they are lexed as tokens and fail.
- Terminal declarations (`Word: /.../;`) are *named productions* in prl's model,
  so one terminal can be referenced under different `@member` names (here `Word`
  serves both the type and the scope).

## Layout & regeneration

| file | role |
| --- | --- |
| `conventional_commits.par` | the grammar — edit this |
| `src/parser.rs` | generated LL(1) parser |
| `src/grammar_trait.rs` | generated AST types, hook trait, auto adapter |
| `src/main.rs` | semantic actions + demo CLI |
| `testdata/commit.txt` | sample commit message |

After editing the grammar, regenerate and check:

```sh
cargo run -p prl --bin prl -- \
    -f conventional_commits.par \
    -p src/parser.rs \
    -a src/grammar_trait.rs
```

(`prl -f <file>` without `-p` only validates the grammar — a fast iteration
loop.) The generated files are committed, like the other examples in this
repository; see the root `README.md` for the `build.rs` wiring variant.

## Ideas for extending it

- Parse several commit messages per file (e.g. an exported issue or changelog)
  and emit a structured report.
- Drive `KNOWN_TYPES`, footer token rules and body classification from a config
  file instead of hard-coding them.
- Compare against an LALR(1) variant (`%grammar_type 'LALR(1)'`) to see how the
  table-driven engine handles the same structure.
- Wire it into CI: validate commit messages in a pre-commit hook or GitHub
  Action and auto-generate changelog entries from the footers.