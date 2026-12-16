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

**Editors / UX**
- Undo/redo in the item, lang, STORM, script and config editors. (Recovery dumps cover crashes; undo is the everyday version. Too big to bolt on casually — needs a per-editor history design.)
- Screenshots/GIF in the README (needs a real desktop session to capture honestly).

**Performance**
- Persistent on-disk index of vanilla data keyed by game version / pak mtimes, if startup ever hurts again. (Parallel filtered loading fixed the minute-long startup; a cache adds invalidation complexity, so only with profiling evidence.)
- Criterion benchmarks with a stored baseline for hot paths (item load, relation index, pak scan), replacing the ad-hoc `examples/perf.rs`.

**Code health**
- Split `pages.rs` (~6.7k lines) into `pages/<page>.rs` before the next big feature lands in it, or at ~8k lines, whichever comes first. `services.rs` split by responsibility if it grows similarly.
- Full typed error kinds (`Parse { file, line }`, `UnsafePath`, `Limit`, ...) replacing the remaining `Error::Msg(String)` catch-all, if/when a caller needs to match on kinds rather than display text.
- Edition 2024 migration (`cargo fix --edition`) once the MSRV floor makes it free.
- Coverage reporting (`cargo llvm-cov`, informational) and egui snapshot tests (`egui_kittest`) for crash-on-render regressions.
- Coverage-guided `cargo-fuzz` targets for archive extractors and the PAK reader. (Seeded pseudo-random tests cover these in CI today; cargo-fuzz needs nightly + corpus upkeep.)
- `cargo deny` for license/ban/source policy on top of `cargo audit` + Dependabot (needs an exception for the bundled UnRAR licence).
- Move `.properties` config files to a versioned format with migration, if a key ever needs changing incompatibly. (Current formats are stable and user-editable; migration risk outweighs benefit until then.)
- Unicode NFC normalization in archive collision detection (needs a normalization table/dependency; case-fold + trailing dot/space trimming covers the common cases today).
- Free-disk-space check before archive extraction (std has no query and `unsafe` is forbidden, so this needs a dependency or a platform helper; per-entry/total caps + cleanup bound the damage today).
- Warn before export/install if KCD2 is running (Windows file locks cause confusing partial failures).
- Export preview: "files that will change" list before export, plus a CLI dry-run flag.
- Game-patch regression snapshot: keep a local `--scan-paks` summary and diff it after each KCD2 update to catch parser breakage (CI can't ship game files).
- Release provenance attestation (`actions/attest-build-provenance`) and an SBOM (`cargo-cyclonedx`) next to `SHA256SUMS.txt`, as a stand-in until code signing.
