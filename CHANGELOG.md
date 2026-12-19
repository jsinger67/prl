# Changelog

All notable changes to this repository are documented here. The file covers
both crates published from it — `prl` (the generator and its CLI) and
`prl_runtime` (the library generated parsers depend on) — which share a
version number and are released together.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

### Added

- The `prl` CLI reports the total runtime of every invocation once it has
  completed (`Elapsed time: X ms`). It goes to stderr so redirected output of
  machine-readable subcommands such as `format` stays clean; the JSON example
  binary reads its input from a file argument now and prints its runtime too.
- Check-only mode prints a stderr heartbeat (`Still checking grammar ...`)
  once its analysis runs past five seconds — large grammars otherwise look
  hung without progress, while quick checks stay completely silent.

### Changed

- CLI summaries now name the grammar type with its actual lookahead:
  generation reports e.g. `LL(2) parser` instead of the generic `LL(k)` — the
  maximum lookahead determined during analysis, the value generated parsers
  bake in as `LOOKAHEAD_K`. The check-only mode (`prl -f <file>` without `-p`)
  reports the type for the first time. LALR(1) keeps its fixed name; grammars
  declared via `%grammar_type` are annotated `(per %grammar_type)` in both
  paths. The determined lookahead is exposed to library users as
  `BuildOutcome::llk_k`.
- Check-only mode now verifies grammars declared as LALR(1) too: it builds
  their parse table up front, so construction problems surface immediately
  instead of at generation time. The summary names the determined type and
  its facts inline — `LL(k)` for LL(k) grammars, the conflict total for
  LALR(1) ones, with a shift-reduce / reduce-reduce breakdown when any are
  resolved (generated parsers document them the same way). Cost is roughly
  that of one parser generation; LL(k) grammars are unaffected.

### Removed

- The `-l/--lalr` flag; parser-kind selection is now the explicit
  `-g/--grammar-type <TYPE>` (`LL(k)` or `LALR(1)`, case-insensitive, legacy
  `LR(1)` accepted). It overrides a grammar's `%grammar_type` declaration in
  both directions — previously LALR(1) could be forced but LL(k) could not —
  and applies to check-only mode as well. The type vocabulary is shared with
  the directive through `builder::parse_grammar_type`, so future grammar kinds
  only need a single match arm.

### Fixed

- Check-only mode no longer applies the LL(k) decidability analysis to
  grammars declared as LALR(1): such grammars have no finite lookahead on
  which their productions can be distinguished, so FIRST/FOLLOW tuple sets
  grew without bound and the check appeared to hang. The LL-only subcommands
  (`decidable`, `conflicts`, `calculate-k-tuples`) and `left-factor` now
  refuse LALR(1) grammars up front with a message naming the tool and its
  declared type, instead of applying an analysis that has no meaning for
  them.

## 0.1.2 — 2026-12-18

### Fixed

- `snake_case()` no longer inserts a second underscore when the input name
  already contains one: `CHARACTER_STRING` now maps to `character_string`
  instead of `character__string` (which triggered `non_snake_case` warnings
  in generated traits, e.g. Pascal grammars).
- Grammars declaring more than one `%block_comment` style (Pascal has both
  `(* *)` and `{ }`) previously kept only the last directive — earlier
  comments were silently dropped, so their opening delimiters got tokenized
  as ordinary character terminals. All declared styles are now accumulated
  into the block-comment terminal and compiled side by side; the PAR
  renderer emits one directive per pair.

## 0.1.1 — 2026-12-18

### Changed

- Cargo manifests: explicit `readme` and `documentation` fields, so
  crates.io shows the README on the crate page.

### Removed

- Generated parsers no longer carry the `// prl-generated-by:` marker line
  (generator version + grammar hash). Provenance is left to git; the stamp
  produced spurious diffs whenever only the generator was upgraded while the
  grammar stayed the same. The content hash remains available as
  `BuildOutcome::grammar_hash` metadata.

## 0.1.0 — 2026-12-18

Initial public release: a Rust-only, dependency-light reimplementation of the
parol parser generator (functionally on par with parol 5.x, without its
syn/petgraph/lalr dependency chain), self-hosting in that it parses `.par`
grammar files with a parser generated from prl's own grammar.

### prl

#### Added

- Bootstrapped `.par` frontend: `parse_grammar()` is now the generated parser
  produced from `src/par_parser/prl.par`, including the syntax-level AST,
  parse errors with offsets, and the runtime adapter for grammar building.
- CLI: check-only mode (`prl grammar.par` without output arguments runs the
  full pipeline up to decidable analysis and reports the result).
- CLI analysis subcommands: `first`, `follow`, `decidable`, `conflicts`,
  `format`, `left-recursions`, `left-factor`; plus a `productivity` tool.
- CLI flags `-e/--expanded` (write the expanded grammar) and
  `--max-parsing-depth` wired through builder and generator.
- Complete, rustfmt-clean project scaffolds via `prl new`.
- Raw identifiers for names derived from Rust keywords.

#### Changed

- Lookahead DFAs are minimized before baking them into parsers (partition
  refinement on equivalent states; conflict detection still runs beforehand).
  Lookahead transitions are emitted as compact `RtTrans(from, terminal, to,
  prod)` tuple literals with a `#[rustfmt::skip]`-marked static, so tables
  stay dense instead of being reflowed. Together these cut the generated
  parser for the veryl grammar from ~2.5M lines down to ~109k — smaller than
  the parol baseline it was compared against.
- FIRST/FOLLOW analysis speedup with optional log-based tracing; builder
  change detection delegates to cargo's official mechanism.

#### Fixed

- Block comments must end at the first `*/`: the scanner's KMP-style comment
  automaton previously committed at the last occurrence (longest match), so
  inputs containing two block comments were tokenized as one fused token.
  Accepting states are now absorbing, matching C-style semantics.
- Cut-marked (`^`) non-tail fields are kept in list iteration items; a struct/
  method field-plan mismatch previously dropped them from initializers.
- `START_SYMBOL` is typed as `NonTerminalIndex` instead of a raw index.

### prl_runtime

#### Added

- Initial release: token streams with k-lookahead, the generated scanner DFA
  driver, token kinds for reserved terminal indices (EOI, NEWLINE, whitespace,
  comments), error reporting, and an optional `reporting` feature — all with
  zero external dependencies.
