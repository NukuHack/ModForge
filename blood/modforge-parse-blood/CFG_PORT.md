# cfg — Blood port

Port of `crates/modforge-parse/src/cfg.rs` (2,120 LOC) plus its
tests (`cfg/tests.rs` 521 + `cfg/document_tests.rs` 353) from
ModForge (Rust) to Blood 0.0.30. The pure core is cap-free;
the filesystem wrappers declare `needs { std.sys.Fs }`.

## Files

- `cfg.blood` — comment splitting/rewriting, `parse_config`,
  syntax checks, `CfgDocument` (byte-exact unedited rendering,
  touched-line patching, duplicate analysis/resolution),
  `plan_save_mod_config`, and the filesystem wrappers
  `load_config_file` / `load_game_config` / `load_mod_config`
  / `save_mod_config` / `CfgDocument.load` / `CfgDocument.save`.
- `cfg_catalog.blood` — `CvarInfo` semantics, `cvar_catalog` /
  `cvar_info` / `cvar_category`, `parse_cvar_dump`.
- `cfg_catalog_data.blood` — generated: the bundled
  `assets/cfg/kcd2-cvars.en.tsv` embedded verbatim (the Rust
  original uses `include_str!`) plus the sorted key table used
  for binary-search catalog lookup. Regenerate from that TSV;
  do not hand-edit rows.
- `cfg_tests.blood`, `document_tests.blood` — all 24 Rust tests
  ported with the same fixtures/assertions, plus a generated-
  document render-fixpoint test (400 documents) and a catalog-
  helpers test.

## Filesystem wrappers

Ported, wired through the pure cores
(`parse_config_bytes`, `merge_configs`,
`CfgDocument.parse_bytes`/`render_bytes`,
`plan_save_mod_config`): `load_config_file` (lossy, missing
→ empty), `load_game_config` (autoexec+user merge),
`load_mod_config` + `save_mod_config` (case-insensitive
`mod.cfg` resolution via `paths.existing_child_ci`,
validation before disk, folder created only on write,
header-only-cfg rules from the plan), and
`CfgDocument.load`/`save` (byte-exact unedited). Paths are
`str`; a non-UTF-8 case-variant `mod.cfg` name resolves
lossily.

## Semantic differences forced by Blood

- `Config` is a wrapper struct around `std.OrderedMap`
  (no type aliases); lookup/insert/len/pairs/keys are methods.
- `CfgDocument.render()` is Rust's `Display`;
  `CfgDocument.eq_lines()` is Rust's line-only equality
  (derived `Eq` also compares the original-bytes snapshot).
- `active_key_counts()` returns sorted `Vec<(str, u64)>`
  instead of `BTreeMap`.
- No cached catalog: `cvar_catalog()` parses the embedded
  TSV per call and returns owned rows; `cvar_info()` returns
  an owned row. Space-form setting recognition binary-
  searches a generated key table instead.
- `is_system_cfg` takes path text and splits on both `/`
  and `\` (Rust `Path` on Linux splits only on `/`).
- Unicode lowercase is Blood's simple case mapping, not
  Rust's full mapping (differs on `İ`, final sigma); only
  reachable via non-ASCII config keys in the save-plan
  equality check and `CvarInfo.matches`.
- Error messages match Rust's, minus the file path the
  pure core does not know.
- Rust Unicode-whitespace trimming and `str::lines`
  semantics are reproduced by hand (Blood's are ASCII-
  flavoured), so NBSP/legacy spacing round-trips as before.

## Helpers

Shared helpers live in their home modules (`util`:
`cmp_ignore_ascii_case`, `contains_ignore_case`, `join_path`;
`paths`: `existing_child_ci`). `parse_f64_rust` stays local
on purpose: cfg's Rust sites use bare `f64::from_str` (no
trim, no suffix strip), which differs from
`util.parse_double` on both counts. Errors are
`CfgError` + `fails` rows.
