# Roadmap

Ideas that are not implemented yet (pull requests welcome).

**Editors**
- Animation database (`.adb`) browser/editor on top of the typed parser (fragments, layers, procedurals, blend lists, SubADBs already parse and round-trip against the full Mannequin set; `--scan-paks --audit-unused` flags shapes beyond the known examples). Mannequin companion XML (TagDefinition, ControllerDef, MannequinPreview) still only parses generically. Parse more file types: BehaviorTrees, `.gfx`, `.bk2`. (`.mtl` materials have a typed parser + Materials page; `SurfaceTypes` already parses; a full `--scan-paks` of the game data shows no text/XML/JSON format left unparsed, only binary payload.)
- Editors (parsers done 2026-12-16/17) for the formerly accepted-but-unused families: Skald quest/dialog graph editor, Prefab editor, `.cdf` editor, BehaviorTree/level-Objects/database-table editors on the generic game-XML registry. A fresh full-game `--audit-unused` should now flag only genuinely novel shapes; rerun it after game updates and widen the registry from findings.
- Derive more editors from the game's `.xsd` schemas.
- Checker: schema validation for more `.xsd` files beyond item.xsd.
- Files page: browse files inside paks.
- Validate on a real install that the game honours 0-byte `.tbl` overrides packed into `data.pak`.

**Mods**
- Write binary `.tbl` tables (currently read/parsed, not written).
- Integrate with the official KCD2 modding tools/editor where they expose something ModForge can't do itself.

**Distribution**
- Code signing / notarisation of the Windows and macOS packages.

**Editors / UX**
- Screenshots/GIF in the README (needs a real desktop session to capture honestly).

**Performance**
- Persistent on-disk index of vanilla data keyed by game version / pak mtimes, if startup ever hurts again. (Parallel filtered loading fixed the minute-long startup; a cache adds invalidation complexity, so only with profiling evidence.)

**Code health**
- Full typed error kinds (`Parse { file, line }`, `UnsafePath`, `Limit`, ...) replacing the remaining `Error::Msg(String)` catch-all, if/when a caller needs to match on kinds rather than display text.
- Per-page state structs with `fn ui(&mut self, ctx: &mut PageCtx)` so pages cannot reach any `App` field; split `pages/config.rs`/`pages/scripts.rs` when they grow.
- Move `.properties` config files to a versioned format with migration, if a key ever needs changing incompatibly. (Current formats are stable and user-editable; migration risk outweighs benefit until then.)
- A valid RAR seed fixture for the cargo-fuzz archive corpus.
