# Changelog

All notable changes to this repository are documented here. The file covers
all crates published from it — `prl` (the generator and its CLI),
`prl_runtime` (the library generated parsers depend on) and `prl_layout`
(parse tree visualization) — which share a version number and are released
together.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

## 0.2.0 - 2027-01-02

### Added

- **Opt-in error recovery for the LR engine** (`prl_runtime`): the LALR(1)
  parser can now recover from syntax errors instead of aborting at the first
  one. Generated parsers expose `Parser::with_recovery(bool)` (off by
  default — strict mode is untouched, so existing callers see no behavior
  change); every distinct error is reported through the new
  `UserActionsTrait::on_syntax_error` hook (default no-op, so grammars and
  traits keep compiling unchanged), while `parse()` still fails with the
  *first* error — the contract language tooling relies on. Recovery itself is
  table-driven panic mode: after an error it pops states until the offending
  token becomes acceptable at some state on the stack — accepting *reduce*
  actions as resync points too, so expression-spine slots (e.g. an assignment
  with a missing right-hand side) resynchronize in place instead of cascading
  into shallower wrong-context slots — and falls back to token deletion when
  no state accepts the token at all. Reports are deduplicated by position and
  capped at 20 per parse; recovery that reaches end-of-input without a resync
  point stops like strict mode. It stays off by default because recovery can
  shroud the first occurrence of an error; language servers wanting
  multi-diagnostic documents opt in. LL-engine recovery (parol-style lookahead
  alignment) is deferred. For debugging, `PRL_PARSE_TRACE=1` dumps every
  state/token/action step and resync decision to stderr.
- `prl_layout` labels terminal and skipped leaves with the input text they
  were scanned from (`12`, `// my comment`) instead of their grammar symbol
  names — pass the source via the new `Layouter::with_source`. Labels longer
  than the maximum width are truncated with an ellipsis, so multi-line tokens
  stay readable (default 60 characters, settable via `with_max_label_len`);
  trees without recorded spans simply keep their symbol names. To feed this,
  `prl_runtime` parse-tree nodes now record the byte span of their scanned
  text (`source_start`/`source_end`, sentinel `NO_SOURCE_OFFSET`), filled in
  by both parser engines while scanning. Additive: existing behavior and
  outputs are unchanged unless a source is handed over.
- New example `examples/conventional_commits`: a Conventional Commits parser
  (LL(1)) demonstrating scanner states — the first colon switches into a
  state where each remaining line is captured as a single token — plus
  semantic actions that classify body/footer lines and validate the commit.
- The `calc` example now mirrors parol's calc example in full: the grammar
  grew from plain arithmetic to instructions with variable assignments, the
  complete operator precedence chain (`||`, `&&`, `|`, `&`, equality,
  relational, shift, addition, multiplication, right-associative `**`), unary
  negation and parenthesized subexpressions. The evaluation lives in a new
  `src/calc_grammar.rs` (operator tables as `TryFrom<&str>`, environment
  `BTreeMap`, right-to-left chained assignments) and reproduces parol's
  results — including division-by-zero handling — on the shared test input
  `calc_test.txt`, whose output is byte-identical to parol's example. The
  `--svg <FILE>` option is retained as an extra flag; a README documents the
  example and the regeneration command.
- Migration guide (`docs/migration-from-parol.md`): new section *"List
  ordering — read this when porting semantic actions"*. prl's generated list
  vectors arrive reversed w.r.t. source order (completion order, unlike
  parol, which compensates via `pop_and_reverse_item`), so ports need `.iter().rev()`
  for left-associative chains — while already-reversed vectors iterate
  forward where parol used `.rev()`. The section covers both pitfalls, the
  contract itself is pinned by the generator's bootstrap frontend.

### Changed

- Parser runtimes got a profiling-driven optimization pass (~22 % faster parse
  times on a 2.25 MB document in the repository benchmark). `prl_runtime`:
  incrementally maintained non-skip token counts instead of rescanning the
  buffer per lookahead (kind peeks no longer clone tokens), O(1) child appends
  in `TreeBuilder`, a reused scratch buffer for semantic-action children, and
  allocation-free reduction drains in the LR engine. Generated code: `classify()`
  is now an O(1) ASCII lookup table plus a binary interval search instead of a
  linear class chain, and cyclic AST fields whose type is already `Vec<…>` are no
  longer boxed again (~56k fewer allocations on canada.json). No public API
  changes; all example and benchmark parsers were regenerated with the updated
  generator.
- Release hygiene: the workspace is warning-free under `cargo clippy
  --workspace --all-targets` and `cargo test --no-run` again — the calc
  operator tables keep parol's `TryFrom<&str>` shape behind the correct
  allow attribute, the json canada bench sheds two style nits, and its
  bench-only `criterion` dev-dependency no longer trips cargo's
  unused-dependency lint (it is invisible to `cargo test`, which does not
  build bench targets).

## 0.1.3 - 2026-12-20

### Added

- The `prl` CLI reports the total runtime of every invocation once it has
  completed (`Elapsed time: X ms`). It goes to stderr so redirected output of
  machine-readable subcommands such as `format` stays clean; the JSON example
  binary reads its input from a file argument now and prints its runtime too.
- Check-only mode prints a stderr heartbeat (`Still checking grammar ...`)
  once its analysis runs past five seconds — large grammars otherwise look
  hung without progress, while quick checks stay completely silent.
- New crate `prl_layout`: lays out the parse trees of generated parsers in
  the plane and renders them as SVG files, so grammar developers can see how
  the parser actually expands their rules (skipped tokens are drawn in a
  muted gray). Public API: the `Layouter` builder (`with_file_path`, `embed`,
  `write`) plus the `Embedding`/`EmbeddedNode` structures and the `Drawer`
  trait for custom renderers. The layout algorithm is a port of the one used
  by parol's `syntree_layout`, adapted to `prl_runtime`'s arena tree — with
  an iterative walk, so deeply nested inputs cannot overflow the stack.
  The calc and json examples gained a `--svg <FILE>` option demonstrating
  it. Like everything else in this repository, `prl_layout` follows the
  shared release train (its first published version is `0.1.2`).

### Changed

- `prl_runtime::tree::Tree` gained `terminal_name()` and `non_terminal_name()`
  accessors exposing the display names embedded by the generated parsers;
  `prl_layout` labels tree nodes with them. Additive, no existing behavior
  changed.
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
