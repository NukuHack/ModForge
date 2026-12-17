# Roadmap

What's left, in priority order (pull requests welcome). Implemented
features and their verification status live in [GUIDE.md](GUIDE.md);
this file is only what's not done.

How to read it: tiers are ordered by user impact — crash prevention
beats new capability beats polish. Within a tier, order is the
suggested build order; `→` marks a dependency (do the left first).
Effort is rough (S = a sitting, M = a day-ish, L = multi-day).
**Gate** says what "done" needs beyond tests: 🎮 in-game validation,
🖥️ a real desktop, 📊 profiling evidence. Gated items are not plain
TODOs — don't start them without the gate.

## Tier 1 — Crash prevention

| Item | Effort | Gate / done means |
|---|---|---|
| PTF checker: flag 0-byte vanilla-named `Libs/Tables/**/*.tbl` and full-file table overrides in imported paks/loose mods, offer in-place fix (detail below) | M | Fixture paks per class; fix never rewrites silently |
| Manifest check: warn when `supports` is widened past the game version a mod was made for, especially with the above | S | Warning shown before install/export |
| PTF converter: full-file override → patched table with only differing rows/attrs (Warbox "Save Patch" is the reference; modding.wiki PTF guide) | M | 🎮 Converted mod loads *and applies*; delete-all-rows question answered first (below) |
| Real binary `.tbl` writer: reverse format from vanilla `.tbl`/XML pairs, round-trip, generate valid (incl. empty) tables | L | 🎮 Only route making a vanilla-named override certainly apply; also load-time optimisation |

Order matters: checker → converter → binary writer. Each step is
useful alone; the writer makes the converter's hardest cases moot.

### PTF / `.tbl` evidence and open questions

From the 2026-12-17 anyperk crash (game 1.5.6):

- `anyperk.pak` and `Inclusiveperk.pak` are byte-identical (0-byte
  `perk2perk_exclusivity.tbl` + XML with one dummy empty-id row).
  The original manifest (`supports 1.1.*`) kept the mod disabled on
  1.5.6, so it "worked" by never loading; a `1.*` repackage enabled
  it and startup died with "Load of table 'perk2perk_exclusivity'
  has failed" / database error. Bisect: clean zero-row XML + 0-byte
  `.tbl` still crashes, clean XML without `.tbl` loads — the empty
  vanilla-named `.tbl` is the crasher, no XML fallback. (Dummy-row
  XML without `.tbl` was not tested.)
- Checker classification: patch table (`<table>__<mod>`, appears
  harmless, nothing vanilla to shadow) vs vanilla-named
  (startup-crash risk). Fix: drop the `.tbl`, optionally clean
  dummy empty-id rows, re-pack; show exact entries first.
- Converter open question: can a patch express deleting every row
  (the exclusivity-removal case), or is a zero-row patch ignored?
  Check the PTF guide / official tools before promising conversion
  for delete-all mods.
- Mitigation already shipped: export generates no 0-byte `.tbl`
  shadow for vanilla-named tables and a loose one no longer packs
  (patch tables keep the shadow pending validation 2).
- 🎮 Validation still owed: (1) does XML-only vanilla override win
  over the vanilla `.tbl`, per table (loading ≠ applying)? (2) Is
  the 0-byte `.tbl` beside `__<mod>` patch tables needed, or dead
  weight export can stop emitting? (3) Does the dummy empty-id row
  alone break loading? (4) Do other vanilla tables crash the same
  way, or only ones without a vanilla `.tbl` counterpart?

## Tier 2 — Headless CLI

The GUI covers these; scripts/CI can't. `--scan-paks`,
`--export-plan`, `--settings`/`--set` and `tex` exist; the rest of
the mod lifecycle doesn't.

| Item | Effort | Gate / done means |
|---|---|---|
| `--export <mod>` silent pack (KCD-Mod-Builder `-silent PresetName` is the reference) | M | Exit code + `--json` report; same output as GUI export |
| `--validate <mod>`: manifest, table XML, localisation keys, PTF checker findings | M | Depends on Tier 1 checker for full value; usable in CI |
| `--list-mods` / `--conflicts`: loadout + conflict report as text/`--json` (GUI Conflicts page logic exists) | S | Matches GUI verdicts on same fixture |
| Export presets (named option sets) → silent pack by preset name | S | After `--export`; presets stored in config |
| Copy `modding_eula.txt` into new mods, if the game requires it | S | 🎮 Confirm requirement first |
| Pak size splitting on export (configurable limit, `name-part0.pak`…; kcd-toolkit PAK Builder does this) | M | 🎮 Split paks load in game |

## Tier 3 — Editors and coverage

Parsers are done for almost everything (`--scan-paks
--audit-unused` on full game data flags only genuinely novel
shapes); what's left is editing UX per family. Generic XML
view/edit/clone already works via the Files page, so bespoke
editors must beat that to justify themselves.

| Item | Effort | Gate / done means |
|---|---|---|
| `.adb` browser/editor on the typed parser (96 files, ~26k fragments) | M | 🖥️ GUI eyeball; round-trip fixtures exist |
| Lua autocomplete from official `script_bind` docs (muyuanjin/kcd2-mod-docs mirror + `lua_dump_state`) through the existing generator, instead of vanilla call sites only | M | Generator input swap; coverage count vs current |
| Blacksmith recipe-builder wizard: guided form generating Document sketch + `BlacksmithRecipes` + perk + perk_script + `ui_nm/ui_in_recipe_*` rows, ingredient picker, vanilla templates, build-all validation (gap vs KCD2 Recipe Builder 0.2 by jigsawpizzle; derive catalogue from vanilla data, not its unlicensed bundled JSON) | L | 🎮 Generated bundle applies in game; tables already editable individually, this is guided UX |
| Prefab editor; `.cdf` editor | M each | 🖥️ GUI eyeball |
| BehaviorTree / level-Objects / database-table / Mannequin-companion editors on the generic registry | M each | Only where generic editor is demonstrably painful |
| Skald quest/dialog graph editor | L | Graph UX is its own project; Files-page viewer covers inspection meanwhile |
| More `.xsd`-derived editors + schema validation beyond item.xsd | M | Schema-driven, not hand-written per file |
| Parse `.gfx` / `.bk2` (binary payloads) | M | Read-only metadata first |
| Integrate official KCD2 modding tools where they expose something ModForge can't do | ? | Only with a concrete gap named |

## Tier 4 — Distribution and UX

| Item | Effort | Gate / done means |
|---|---|---|
| Screenshots/GIF in README | S | 🖥️ Needs a real desktop session |
| Code signing / notarisation (SignPath.io free-for-OSS Windows, Apple Developer ID macOS; first-start instructions stay on release page until then) | M | External accounts/approval; CI wiring after |
| Accessibility pass: keyboard navigation, contrast both themes, CJK/symbol font fallback (accesskit already enabled) | M | 🖥️ Visual check |
| Translation contribution flow: locales are 100% (259/259) and checker warns on missing keys — document how to contribute a locale/fix in DEVELOPMENT, maybe a `--check-localization` CLI alias | S | Docs only; keeps 100% from rotting |
| Release-notes automation: draft notes from commits since last tag into `docs/release-notes.md` for review | S | Human edits before release; never auto-publish |
| Game-patch re-audit automation: one command/script running `--diff` → `--audit-unused` → summary vs expected (2 vanilla-malformed), per DEVELOPMENT checklist | S | 🎮 Needs updated game data to prove |

## Tier 5 — Performance (profiling-gated)

None of these start on vibes. Each needs 📊 a measurement showing
the current path hurts, then a before/after number.

- Persistent on-disk vanilla index keyed by game version / pak
  mtimes. Parallel filtered loading fixed minute-long startup; a
  cache adds invalidation complexity.
- Scan/audit: borrowed count/shape helpers instead of deep-cloning
  trees, parallel per-pak. Single-threaded today; full-game audit
  completes in seconds-to-minutes.
- One shared parallel helper instead of hand-rolled
  `available_parallelism` + thread-scope pools
  (pak/items/relations/material/tex); work-stealing only if uneven
  pak sizes idle threads. Clone/allocation audit via benches +
  flamegraph on full-game load, fix top offenders only.
- Parallel entry compression on export (`raw_copy_file`).
  Deflate stays level 9: measured 23 MB synthetic table XML,
  level 6 ~2× faster (213 vs 442 ms) but +5.8% size; mod exports
  are small, size wins.
- Binary-size experiment: `opt-level = "s"` vs `3` + fat LTO,
  size against perf timings. Keep `panic = "unwind"`
  (`catch_unwind` job isolation).

## Tier 6 — Code health

| Item | Effort | Notes |
|---|---|---|
| Archive-extraction hardening review: tar/7z symlink/hardlink containment, zip-bomb ratio limits, temp-dir + atomic move | M | Security-relevant; regression test per case. Highest in this tier |
| Cross-platform path tests: case-insensitive FS, Windows reserved names (`CON`, `NUL`), long paths, NFC/NFD collisions | S | Cheap insurance |
| Typed parsers' round-trip is semantic, not lossless: mixed text, comments, interleaved unknown children can move/vanish | M | Preserve ordered children/text, or flag lossy shapes as novel. Matters once editors write these files |
| Per-page state structs (`PageCtx`); split giant page functions and `scan_paks` CLI module, one page at a time behind egui_kittest smoke tests | M | Pure refactor; do opportunistically when touching a page |
| Split largest files (`app.rs`, config page, `cfg.rs`, `adb.rs`, `editors.rs`, `scan.rs`) into module directories | M | Pure moves; same opportunistic rule |
| Full typed error kinds replacing `Error::Msg(String)` catch-all | M | Only when a caller needs to match on kinds |
| Coverage as trend: weekly job flags core-coverage drop beyond threshold | S | Reporting exists; alerting doesn't |
| Valid RAR seed fixture for cargo-fuzz archive corpus | S | Needs a real RAR sample |

Deliberately not planned: `.properties` config migration (churn
until a key must change incompatibly — that change is the trigger,
not before), pedantic/nursery Clippy wholesale (selective lints
only), mmap pak reading (`unsafe_code = "forbid"`).
