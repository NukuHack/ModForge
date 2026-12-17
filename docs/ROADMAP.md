# Roadmap

Ideas that are not implemented yet (pull requests welcome).
Implemented features and their verification status live in
[GUIDE.md](GUIDE.md); this file is only what's left.

**Editors**
- Blacksmith recipe-builder wizard (gap found comparing KCD2 Recipe
  Builder 0.2 by jigsawpizzle): from a product item already in a mod,
  one guided form generates the whole coupled set — `Document` sketch
  in `item__<mod>.xml`, `BlacksmithRecipes__<mod>.xml`,
  `perk__<mod>.xml`, `perk_script__<mod>.xml` and the
  `ui_nm_recipe_*` / `ui_in_recipe_*` localisation rows — instead of
  editing each table row by hand. Needs an ingredient picker (grouped
  smithing/alchemy/other materials, amounts, existence validation),
  vanilla recipes as one-click ingredient templates, category/workpiece
  pairing with a weapon-class mismatch warning, skill-level/minimal-
  quality and sketch defaults (`recipe_smith` icon, parchment model),
  batch storing with Ready/Incomplete status, live XML previews per
  output file, and a build-all validation pass. Derive the ingredient
  catalogue and templates from vanilla game data, not from that tool's
  bundled JSON (no licence, and already stale). (Deferred: every table is already editable
  individually; this is guided UX on top, and the generated bundle
  needs in-game validation before it can be called done.)
- `.adb` browser/editor on top of the typed parser; Skald quest/dialog
  graph editor; Prefab editor; `.cdf` editor; BehaviorTree / level-Objects /
  database-table editors on the generic game-XML registry; Mannequin
  companion XML editors. (Parsers done; a fresh full-game
  `--scan-paks --audit-unused` should flag only genuinely novel shapes —
  rerun after game updates and widen the registry from findings.)
- Derive more editors from the game's `.xsd` schemas; schema validation
  for more `.xsd` files beyond item.xsd.
- PTF checker/converter: flag loose/imported table XML that
  overrides a whole vanilla file instead of patching it
  (`__mod.xml` partial tables are what export already writes);
  offer converting a full-file override to a patched table with
  only the rows/attrs that differ from vanilla (Warbox "Save
  Patch" is the reference). See modding.wiki PTF guide. Same
  checker: flag a 0-byte `.tbl` carrying a vanilla table name
  (e.g. `Libs/Tables/rpg/perk2perk_exclusivity.tbl`) in an
  imported pak or loose mod files — verified 2026-12-17 on
  game 1.5.6 that the loader picks the empty `.tbl` over the
  XML and dies with "Load of table ... has failed" / database
  error, no XML fallback; removing the `.tbl` (clean zero-row
  XML) loads. 0-byte `.tbl` beside a `__<mod>` patch table
  appears harmless (nothing vanilla to shadow). Also warn when
  a manifest's `supports` range is widened past the version a
  mod was made for: that is what armed this crash (original
  `1.1.*` mod stayed disabled on 1.5.6; a `1.*` repackage of
  the identical pak crashed).
- Lua autocomplete from official `script_bind` docs (muyuanjin/
  kcd2-mod-docs mirrors them plus a `lua_dump_state` dump) through
  the existing generator, instead of vanilla call sites only.
- Parse `.gfx` / `.bk2` (binary payloads).

**Mods**
- Pak size splitting on export for very large mods (configurable
  limit, `name-part0.pak`…; kcd-toolkit PAK Builder does this).
- Export presets + silent CLI pack (`--export <mod>` headless,
  KCD-Mod-Builder's `-silent PresetName` is the reference), and
  copy `modding_eula.txt` into new mods if the game requires it.
- Write real binary `.tbl` tables. Export currently generates
  a 0-byte `.tbl` shadow beside every loose `Libs/Tables` XML
  on the assumption it forces XML fallback — disproven for
  vanilla-named tables (see PTF checker above: startup crash
  on 1.5.6, at least for `perk2perk_exclusivity`). Stop
  generating the shadow for vanilla-named tables (XML-only
  loads; whether the XML then wins over the vanilla `.tbl`
  still needs in-game confirmation per table), and keep a
  true binary writer as the load-time optimisation.
- Integrate with the official KCD2 modding tools/editor where they expose
  something ModForge can't do itself.

**Distribution / UX**
- Code signing / notarisation of the Windows and macOS packages
  (SignPath.io free-for-OSS for Windows, Apple Developer ID for
  macOS; until then first-start instructions stay on the release page).
- Screenshots/GIF in the README (needs a real desktop session).
- Accessibility pass: keyboard navigation and contrast in both
  themes, CJK/symbol font fallback coverage for all locales
  (accesskit is already enabled).

**Performance**
- Persistent on-disk index of vanilla data keyed by game version / pak
  mtimes, if startup ever hurts again. (Parallel filtered loading fixed
  the minute-long startup; a cache adds invalidation complexity, so only
  with profiling evidence.)
- Scan/audit: borrowed count/shape helpers instead of deep-cloning trees,
  parallel per-pak processing. (Single-threaded today; audit of the full
  game still completes in seconds-to-minutes, so only with profiling.)
- One shared parallel helper instead of the hand-rolled
  `available_parallelism` + thread-scope pools in pak/items/relations/
  material/tex; consider work-stealing only if profiling shows uneven
  pak sizes idling threads. Clone/allocation audit on hot paths via
  benches + flamegraph on a full-game load, fix only top offenders.
- Parallel entry compression on export (pre-compress entries across
  cores, `raw_copy_file` into the pak) for very large mods. Deflate
  level stays 9: measured on 23 MB synthetic table XML, level 6 was
  ~2x faster to compress (213 ms vs 442 ms) but +5.8% pak size;
  mod exports are small enough that size wins.
- Binary-size experiment: `opt-level = "s"` (or per-crate) vs current
  `3` + fat LTO, size against perf-example timings. Keep
  `panic = "unwind"` (job model depends on `catch_unwind`).

**Code health**
- Full typed error kinds replacing the remaining `Error::Msg(String)`
  catch-all, if/when a caller needs to match on kinds.
- Per-page state structs with `fn ui(&mut self, ctx: &mut PageCtx)`;
  split giant page functions (`config_page`, `item_detail`,
  `material_detail`, `scripts_page`, `settings_page`) into section
  functions and `scan_paks` out of `main.rs` into a CLI module,
  one page at a time behind the egui_kittest smoke tests.
- Split largest files into module directories (`app.rs`, config page,
  `cfg.rs`, `adb.rs`, `editors.rs`, `scan.rs`) as pure move-refactors.
- Cross-platform path tests: case-insensitive filesystems, Windows
  reserved names (`CON`, `NUL`), long paths, NFC/NFD collisions.
- Archive-extraction hardening review: symlink/hardlink entries in
  tar/7z contained, zip-bomb ratio limits on nested archives,
  temp-dir + atomic move; regression test per case.
- Coverage as a trend: weekly job flags a core-coverage drop beyond
  a threshold instead of only reporting a number.
- Move `.properties` config files to a versioned format with migration,
  if a key ever needs changing incompatibly.
- A valid RAR seed fixture for the cargo-fuzz archive corpus.
- Typed parsers' round-trip is semantic, not fully lossless: mixed text,
  comments and interleaved unknown children can be lost or moved.
  Preserve ordered children/text, or flag lossy shapes as novel.
