//! `prl-bench-json` — end-to-end parsing benchmark comparing **prl** and
//! **parol** on the same JSON document (canada.json, ~2.2 MB GeoJSON).
//!
//! The bench target lives in `benches/compare.rs`. The prl-side parser code is
//! included by path from `examples/json` (single source of truth); the
//! parol-side generated files are snapshotted under `parol_generated/`.
