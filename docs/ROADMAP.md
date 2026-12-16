# Roadmap

Ideas that are not implemented yet (pull requests welcome).

**Editors**
- Parse more file types: `.adb` (animation database), BehaviorTrees, `.gfx`, `.bk2`. (`.mtl` material XML and `SurfaceTypes` already parse; a full `--scan-paks` of the game data shows no text/XML/JSON format left unparsed, only binary payload.)
- Derive more editors from the game's `.xsd` schemas.
- Make the checker look at more than `Libs/Tables`.
- Files page: for files inside paks, allow overriding base-game data with a 0-byte `.tbl`.

**Mods**
- Write binary `.tbl` tables (currently read/parsed, not written).
- Integrate with the official KCD2 modding tools/editor where they expose something ModForge can't do itself.

**Distribution**
- Code signing / notarisation of the Windows and macOS packages.
