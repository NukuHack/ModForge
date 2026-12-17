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
  bundled JSON (no licence, and already stale). Prerequisite fix:
  relations don't recognise `Document.BlacksmithRecipeId` (non-UUID
  `r_*` ids) or a recipe's `UIName`/`UIDesc` `StringName` localisation
  keys as references, so Related/bundle-clone can miss the sketch and
  its localisation. (Deferred: every table is already editable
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
- Files page: browse files inside paks.
- Parse `.gfx` / `.bk2` (binary payloads).

**Mods**
- Write real binary `.tbl` tables (0-byte `.tbl` shadows forcing
  the XML fallback are generated on export; a true binary writer
  would only be a load-time optimisation).
- Integrate with the official KCD2 modding tools/editor where they expose
  something ModForge can't do itself.

**Distribution / UX**
- Code signing / notarisation of the Windows and macOS packages.
- Screenshots/GIF in the README (needs a real desktop session).

**Performance**
- Persistent on-disk index of vanilla data keyed by game version / pak
  mtimes, if startup ever hurts again. (Parallel filtered loading fixed
  the minute-long startup; a cache adds invalidation complexity, so only
  with profiling evidence.)
- Scan/audit: borrowed count/shape helpers instead of deep-cloning trees,
  parallel per-pak processing. (Single-threaded today; audit of the full
  game still completes in seconds-to-minutes, so only with profiling.)

**Code health**
- Full typed error kinds replacing the remaining `Error::Msg(String)`
  catch-all, if/when a caller needs to match on kinds.
- Per-page state structs with `fn ui(&mut self, ctx: &mut PageCtx)`;
  split `pages/config.rs`/`pages/scripts.rs` when they grow.
- Move `.properties` config files to a versioned format with migration,
  if a key ever needs changing incompatibly.
- A valid RAR seed fixture for the cargo-fuzz archive corpus.
- Typed parsers' round-trip is semantic, not fully lossless: mixed text,
  comments and interleaved unknown children can be lost or moved.
  Preserve ordered children/text, or flag lossy shapes as novel.
