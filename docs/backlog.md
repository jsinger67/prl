# Backlog

Planned work that is not released yet. Keep entries short and actionable;
remove a section once the feature shipped (and note it in CHANGELOG.md).

## prl_layout: show the scanned token text instead of terminal names

Terminal (and skipped) leaves currently render their grammar symbol name
(`Number`, `Whitespace`). Rendering the *actually scanned* input text —
`'12'`, `// my comment` — is what parol users got from syntree_layout's
`embed_with_source`. The information already exists at scan time; it is only
dropped on the way into the tree.

### Prerequisites (verified against 0.1.3)

- `prl_runtime::token::Token` carries `text: &'t str` and a `location: Location`.
- `Location` stores byte offsets `start`/`end` (inclusive/exclusive), plus line
  and column for error messages.
- The only missing link: `TreeBuilder::add_token()` keeps neither the text nor
  the location; tree nodes record only token numbers as diagnostics.

### Design sketch

1. `prl_runtime::tree::Node` gains `source_start: u32` / `source_end: u32`,
   filled from `token.location.start`/`.end` in `TreeBuilder::add_token()`
   (~8 bytes per leaf node, negligible on the parse path). The existing
   token-number fields stay as they are.
2. `prl_layout` gains a source-aware layout mirroring syntree_layout's API:
   e.g. `Layouter::new(&tree).with_source(input)` — terminal and skip leaves
   are labeled with `input[source_start..source_end]`, non-terminals keep
   their names.
3. Guard the slice: Rust string slicing requires char boundaries, so check
   `is_char_boundary` (and clamp the length) before slicing; fall back to the
   symbol name on mismatch. Scanner offsets should already be boundary-safe
   since the DFA matches whole tokens — the guard is belt-and-braces.
4. Cosmetic: multi-line block comments would explode into tall labels —
   collapse them to the first line or truncate with an ellipsis. Decide when
   implementing.

### Open question (deferred)

Should the source be handed over via a `with_source` builder step, or as a
separate `embed_with_source` method like syntree_layout has? Either is
additive; decide during implementation.