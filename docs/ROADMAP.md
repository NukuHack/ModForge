# Roadmap

Ideas that are not implemented yet (pull requests welcome).
Implemented features and their verification status live in
[GUIDE.md](GUIDE.md); this file is only what's left.

**Editors**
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
- Validate on a real install that the game honours 0-byte `.tbl`
  overrides packed into `data.pak`.

**Mods**
- Write binary `.tbl` tables (currently read/parsed, not written).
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
