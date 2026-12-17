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
  Patch" is the reference). See modding.wiki PTF guide.
  Detailed plan from the 2026-12-17 anyperk crash (game 1.5.6):
  - Evidence: `anyperk.pak` and `Inclusiveperk.pak` are
    byte-identical (0-byte `perk2perk_exclusivity.tbl` + XML
    with one dummy empty-id row). The original manifest
    (`supports 1.1.*`) kept the mod disabled on 1.5.6, so it
    "worked" by never loading; a `1.*` repackage enabled it
    and startup died with "Load of table
    'perk2perk_exclusivity' has failed" / database error.
    Bisect variants: clean zero-row XML + 0-byte `.tbl` still
    crashes, clean XML without `.tbl` loads — the empty
    vanilla-named `.tbl` is the crasher, no XML fallback.
    (Dummy-row XML without `.tbl` was not tested.)
  - Checker: scan imported paks and loose mod files for
    0-byte `Libs/Tables/**/*.tbl`; classify by stem — patch
    table (`<table>__<mod>`, appears harmless, nothing vanilla
    to shadow) vs vanilla-named (startup-crash risk). Offer
    the fix in place: drop the `.tbl`, optionally clean dummy
    empty-id rows from the XML, re-pack. Never silently
    rewrite a user's pak; show the exact entries first.
  - Manifest check: warn when `supports` is widened past the
    game version a mod was made for — that is what armed this
    crash — especially combined with a vanilla-named 0-byte
    `.tbl` or full-file table overrides.
  - Converter: full-file override -> PTF patch with only
    differing rows/attrs. Open question: can a patch express
    deleting every row (the exclusivity-removal case), or is
    a zero-row patch ignored? Check the PTF guide / official
    tools before promising conversion for delete-all mods.
  - In-game validation still owed: (1) does XML-only vanilla
    override actually win over the vanilla `.tbl`, per table
    (loading is not proof the change applies)? (2) Is the
    0-byte `.tbl` beside `__<mod>` patch tables needed at all,
    or dead weight export can stop emitting? (3) Does the
    dummy empty-id row alone break loading? (4) Do other
    vanilla tables crash the same way, or only ones without a
    vanilla `.tbl` counterpart in `Tables.pak`?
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
- Write real binary `.tbl` tables. Mitigation done
  2026-12-17: export no longer generates a 0-byte `.tbl`
  shadow for vanilla-named tables, and a loose vanilla-named
  0-byte `.tbl` no longer packs (patch tables keep the
  shadow pending validation (2) above). Remaining plan:
  reverse the binary format from vanilla `.tbl`/XML pairs in
  `Tables.pak`, round-trip parse/write against them, then
  generate a valid `.tbl` (including a valid empty one) for
  edited tables — that is the only route that makes a
  vanilla-named override both load and certainly apply, and
  a load-time optimisation for patch tables.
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
