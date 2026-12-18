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
| Extract one core `export_mod_full` first: GUI currently does manifest/config write, fingerprint, version bump around core packing (`pages/mods.rs:575-612` vs `services/export.rs:154-186`), swallowing errors (`mods.rs:461,591,602`); headless export on core alone would silently differ | M | Pin version-bump semantics by test; GUI keeps game-running gate + jobs |
| `--export <mod>` silent pack (KCD-Mod-Builder `-silent PresetName` is the reference) | M | Exit code + `--json` report; same output as GUI export |
| `--validate <mod>`: manifest, table XML, localisation keys, PTF checker findings | M | Depends on Tier 1 checker for full value; usable in CI |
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
| Lua autocomplete from official `script_bind` docs (muyuanjin/kcd2-mod-docs mirror + `lua_dump_state`) through the existing generator, instead of vanilla call sites only | M | Generator input swap; coverage count vs current |
| Blacksmith recipe-builder wizard: guided form generating Document sketch + `BlacksmithRecipes` + perk + perk_script + `ui_nm/ui_in_recipe_*` rows, ingredient picker, vanilla templates, build-all validation (gap vs KCD2 Recipe Builder 0.2 by jigsawpizzle; derive catalogue from vanilla data, not its unlicensed bundled JSON) | L | 🎮 Generated bundle applies in game; tables already editable individually, this is guided UX |
| DDS browser/editor page + DDS handling hardening (detail below): browse/preview/clone/convert/replace textures in place, instead of file-at-a-time Exporter/Importer | M–L | 🖥️ GUI eyeball on real Data; 🎮 replaced texture loads in game. Depends on existing tex engine, not a new codec stack |
| Prefab editor; `.cdf` editor | M each | 🖥️ GUI eyeball |
| BehaviorTree / level-Objects / database-table / Mannequin-companion editors on the generic registry | M each | Only where generic editor is demonstrably painful |
| Skald quest/dialog graph editor | L | Graph UX is its own project; Files-page viewer covers inspection meanwhile |
| More `.xsd`-derived editors + schema validation beyond item.xsd | M | Schema-driven, not hand-written per file |
| Parse `.gfx` / `.bk2` (binary payloads) | M | Read-only metadata first |
| Model export MVP: static `.cgf` (+ `.cgfm` companion) → GLB / Open in Blender via an external converter (detail below) | M | 🖥️ Real model opens in Blender with materials/textures; converter discovery + failure states clear |
| Rigged model export: `.cdf` / `.skin` / `.chr` → GLB / Blender with skeleton, weights, UVs and multi-part characters (detail below) | M–L | 🖥️ Character/animal opens rigged in Blender; proxies segregated, duplicate armatures merged |
| Blender → KCD2 round-trip: add-on exports FBX/DAE, official `rc.exe` compiles `.cgf` / `.skin` + `.mtl` / `.cdf` / DDS (detail below) | L | 🎮🖥️ Edited static and rigged models load and behave in game, helpers/physics included |
| Native (ASI) mod awareness: recognise/package/install `.asi`/DLL + config mods alongside pak mods, DetourModKit + KCD2Tools as references (detail below) | M | 🎮🖥️ Windows game install with a real ASI mod; read-only recognition first, no building/hooking |
| Framework authoring support, if warranted: KCD2Tools Sound Framework / Animation Framework validation or scaffolding (detail below) | M | Only if their formats are documented/stable and authors ask; otherwise detect-and-link-out |

### DDS page and DDS handling

Current state (GUIDE, not duplicated here): the KCD Texture
Exporter/Importer page + `tex convert`/`tex import`/`tex info` CLI
already assemble split DDS (`x.dds` + `.1…N` mips + `.a` alpha) to
TIFF/PNG/complete DDS and back, BC1/BC3/BC5/BC7/RGBA8 via
`rusty_dds`, format profile by suffix (`_dif` BC7 sRGB, `_ddna` BC5,
`_id` bit-exact), normal Z reconstruction, gloss split/merge, batch
recursive. Merge treats a split set as one unit. What's missing is
*browsing and in-place work*: today you must already know the file
and convert it out and back by hand.

**Page** (Files/Materials pattern, no autoload): source selector
(base game Data / mod), Load button in the list area, search by
path, fixed-width virtualized list, detail pane. A split-DDS set is
one row/unit everywhere (`.dds` + `.1`/`.a`/`.1a` parts never
listed, cloned, renamed or converted separately).

- Detail preview: decoded image (checkerboard alpha, zoom/pan,
  channel view R/G/B/A, mip-level selector), dimensions, format/BC
  type, mip count, alpha presence, file/part sizes, source pak +
  inner path, novel/odd header notes.
- Actions: clone into mod at `Data/<inner>` (whole set, overwrite
  confirm), extract set preserving paths, convert/export
  PNG/TGA/TIFF (existing engine), import/replace texture from
  PNG/TGA/TIFF/JPEG — encode BC1/3/4/5/7 as supported by the
  engine/profile, mip generation, split output (`.1…N`/`.a`) or
  combined, profile by suffix with manual override.
- Compare vanilla vs mod version side by side (dimensions/format/
  size diff, blink/slider), bulk convert a selection/folder with
  per-file error report.
- Cross-links: icon textures reachable from the item/perk/buff that
  references them (and back: which items use this icon);
  `.mtl` texture refs (Diffuse/Bumpmap/…) jump to the DDS page
  entry and back to Materials.

**Handling hardening** (core, page-independent; S–M each, do the
first two before the page so preview/validation share them):

- Header parsing robustness: truncated/lying headers, DX10 vs
  legacy FourCC, unknown formats reported not panicked on, fuzz
  corpus entries for the DDS header parser.
- Format detection shared by page/CLI/merge (one place deciding
  BC type, sRGB, alpha, split-set membership from name+header,
  not name alone).
- Thumbnail caching + lazy decode at base-game scale: index from
  central directories only, decode smallest mip first for list
  thumbnails, bounded cache, worker-thread decode, no full-res
  decode for off-screen rows.
- `.dds.*` part assembly/disassembly as a typed core unit
  (missing/extra/orphan parts diagnosed, part order/mip sizes
  validated), reused by page, tex CLI, merge and export packing.
- Validation: power-of-two dimensions where the profile requires
  it, complete mip chain down to 1×1 (or the game's floor),
  alpha companion present when profile expects gloss/alpha,
  warnings surfaced in page + `--validate` (Tier 2) instead of
  failing silently in game.
- Open format questions stay gated: BC5 `_ddna` UNORM vs SNORM
  (GUIDE) needs a real file/`tex info`; BC4/BC7 encode quality
  vs `rc.exe` output is 🎮 in-game comparison before claiming
  parity for replaced textures.

Order: header/format/assembly core → read-only page (browse,
preview, clone, extract, convert out) → replace/import + compare
+ bulk → cross-links. Each stage useful alone; replace is the
🎮-gated one.

### Model / Blender pipeline

References, reviewed 2026-12-17:
[KCD2-ModMaster](https://github.com/realpawski/KCD2-ModMaster) (MIT;
Windows/Python/Qt workbench with a Blender bridge) and
[Cryengine Converter](https://github.com/Markemp/Cryengine-Converter)
(GPL-2.0; the external model converter ModMaster ships and invokes as
`KCD2-Convertor.exe`). Credit both in the README/notices if this lands;
the design below ports ideas and, where useful, MIT-licensed ModMaster
logic with attribution — it does not copy GPL converter code.

Also evaluate, added 2026-12-18:
[LuneMods/KCD2-Blender-Toolkit](https://github.com/LuneMods/KCD2-Blender-Toolkit)
(WIP Blender 4.3 add-on; no licence file in the repo, so reference /
detect-and-invoke only, never copy). It imports `.skin` / `.cgf`
directly in Blender (vertex colours RGB+alpha) and exports back to
`.skin` / `.cgf` through its custom BCry Exporter branch — a possible
alternative or complement to the converter + `rc.exe` path below,
reported working mostly for weapons, helmets, clothing and body
meshes. Before stage 1/3, compare it on real KCD2 models against that
path (geometry, weights, vertex colours, material slots, helper /
physics handling, Blender version range) and decide whether ModForge
should detect/launch it, recommend it, or ignore it in favour of
GLB + `rc.exe`.

Current ModForge state: the Files page can extract/clone raw binary
models (`.cgf`, `.cgfm`, `.cga`, `.chr`, `.skin`, `.cax`) from paks,
`.mtl` materials are editable, split DDS textures can be assembled and
converted, and `.skin` parsing covers the chunk table plus
vertex-color hiding groups. There is no geometry decoding, GLB/glTF
export, 3D preview, or Blender integration yet.

How the reference pipeline works:

- **Game → Blender:** stage the model and companions (`.cgfm`,
  `.skina`), resolve its `.mtl` (embedded material-name chunk first,
  then same-stem/folder heuristics), stage and combine split-DDS
  textures, then run Cryengine Converter with `-glb`, `-material`,
  `-objectdir` and `-embedtextures`. ModMaster post-fixes the GLB by
  injecting `.skin` texcoords because its pinned converter build drops
  them. Its Blender add-on imports the GLB, segregates
  physics/shadow proxies, merges duplicate armatures from multi-part
  `.cdf` characters, and rebuilds material node graphs from staged
  metadata.
- **Blender → game:** this direction does not use Cryengine Converter.
  The add-on exports static meshes as FBX and rigged meshes as
  CryEngine-flavoured DAE, then Warhorse's official `rc.exe` (KCD2
  Modding Tools) compiles `.cgf` / `.skin`, DDS textures, `.mtl` and
  `.cdf`. The valuable glue is material-slot preservation, loose parts
  following their nearest bone, weapon helper points (`slt_*`,
  `pck_ir_*`, `plc_*`, `sharpening_center`), and grafting helper /
  `$physics_proxy` chunks from the base model into the compiled file.
- **Licensing boundary:** ModMaster is MIT and reusable with
  attribution. Cryengine Converter is GPL-2.0, so ModForge must invoke
  it as a separate program rather than copy/link its code into the MIT
  codebase. Bundling the converter binary later means GPL notices plus
  corresponding-source obligations for that binary; detecting a
  user-installed converter / KCD2 Blender Toolkit copy avoids that for
  the MVP. `rc.exe` is detected from the user's official Modding Tools
  install and never redistributed.

Proposed ModForge stages, in order:

1. **Static GLB export (MVP).** Files page actions "Export GLB" and
   "Open in Blender" for `.cgf` (`.cga` only if converter output proves
   sane on real KCD2 files). Core owns staging: model + `.cgfm`
   companion, embedded-`MtlName` extraction, `.mtl` resolution,
   texture staging/combining, converter discovery (configured path →
   bundled/user tools folder → KCD2 Blender Toolkit install), bounded
   subprocess run (no shell, timeout, captured output, clear missing /
   failed-converter errors), and GLB validation before reporting
   success. "Open in Blender" needs no add-on or IPC at first: launch
   Blender with a one-shot startup script that imports the GLB.
   Settings gain converter/Blender paths only if auto-discovery is not
   enough. Staging/cache must clean up after itself and never overwrite
   user files without confirmation.
2. **Rigged export.** `.cdf` multi-part characters, `.skin` and `.chr`:
   parse `CA_SKIN` attachments and skeleton reference, resolve the
   skeleton for loose `.skin` files, convert each part, inject missing
   `.skin` UVs into GLBs, and import into Blender with proxies
   segregated and duplicate armatures merged. This is where a small
   ModForge Blender add-on may become justified for material rebuilds
   and scene setup; installing it into Blender's config must be an
   explicit user action, never silent. Do not copy ModMaster's
   unauthenticated localhost IPC design without an auth/ownership story.
3. **Round-trip compile.** Blender add-on "Export to KCD2": FBX for
   static, DAE for rigged, official `rc.exe` discovery across Steam
   libraries, texture compile to DDS, `.mtl` generation in compiled
   material-slot order, `.cdf` generation against the original game
   skeleton, helper-point editing via empties, and helper/physics
   grafting from the base model. Output lands as loose mod files
   (`Objects/...`) that the existing export/pack path can ship.
   Windows-first because `rc.exe` is a Windows binary; Linux via
   Wine/Proton is unproven and must not be promised until tested.
   A native 3D preview inside ModForge is a separate, optional step
   after GLB export works — the egui renderer cost is not assumed here.

Open questions / validation owed before calling any stage done:

- Converter version: ModMaster pins a specific build (the one the KCD2
  Blender Toolkit ships); upstream has moved on. Pin vs. track upstream
  only after comparing output on real KCD2 static, skinned and
  multi-part models (geometry, normals, UVs, weights, material slots,
  embedded textures, LOD/proxy handling).
- Which formats actually convert cleanly: `.cgf`, `.cga`, `.chr`,
  `.skin` are the plausible set; `.cgfm`/`.skina` are companions, not
  standalone exports; `.cax` is unproven. Animation export
  (`.caf`/`.dba`) is out of scope until model export is solid.
- Material/texture fidelity: embedded material name vs. heuristics,
  missing textures, detail/displacement maps, alpha/gloss handling,
  and how much material reconstruction Blender needs beyond the GLB.
- 🖥️ Desktop checks: Blender version range, add-on install/repair,
  opening into an already-running Blender, and GUI states for missing
  converter/Blender/`rc.exe`.
- 🎮 In-game checks for round-trip: static prop, weapon with helpers
  and physics proxy, rigged clothing/animal on the game skeleton,
  hiding groups still correct after recompile, and animations playing
  unchanged.

### Native (ASI) mods and frameworks

References added 2026-12-18, to evaluate — not commitments, and not
before the pak/editor work above. ModForge today edits data mods
(paks, XML, Lua, textures); these cover the other half of KCD2
modding, native code loaded into the game, which is Windows-only and
has a different crash/security surface.

- [tkhquang/DetourModKit](https://github.com/tkhquang/DetourModKit)
  (MIT; C++23, Windows x64): memory scanning/patching, function and
  vtable hooking, signatures meant to survive game patches, config /
  input handling and DLL lifecycle for ASI-style mods. Not a
  dependency ModForge would link (Rust, cross-platform editor); its
  value here is showing what native mods look like in the wild —
  `.asi`/DLL + INI layout, install location, game-version fragility —
  so ModForge can recognise, package and install them next to pak
  mods, warn on version sensitivity, and attribute crashes/conflicts
  correctly. Building, injecting or hooking from ModForge would be a
  separate decision, not implied by this item.
- [tkhquang/KCD2Tools](https://github.com/tkhquang/KCD2Tools) (MIT):
  a collection of such mods (third-person camera, Henry's Senses
  highlighting, Engine Tweaks; TPVToggle is built on DetourModKit),
  plus two frameworks other mods author against. Sound Framework adds
  sounds/voice lines (subtitles, lip sync, facial moods, replacements)
  without code; Animation Framework merges mods shipping the same
  animation files and adds/replaces clips without shipping the whole
  clip index, with author tools (clip compiler, checker, action
  maker, mocap retargeting, Blender add-on). Evaluate framework-aware
  validation/scaffolding in ModForge only if those formats are
  documented and stable enough and authors actually ask; until then,
  detecting a framework dependency and linking out is the honest
  scope. The repo also hosts Warhorse's Lua scriptbind documentation
  (2025-01-14) — check it as another input source for the Lua
  autocomplete item above, against the muyuanjin mirror's freshness.

Gate for any of this: 🎮🖥️ a Windows game install with a real ASI mod
(and a framework-consuming mod) to test recognition/install against.
Why not now: Tier 1–3 data-mod work first; native support done
half-way (installing DLLs ModForge cannot validate) is worse than
linking out.

## Tier 4 — Distribution and UX

| Item | Effort | Gate / done means |
|---|---|---|
| Screenshots/GIF in README | S | 🖥️ Needs a real desktop session |
| Code signing / notarisation (SignPath.io free-for-OSS Windows, Apple Developer ID macOS; first-start instructions stay on release page until then) | M | External accounts/approval; CI wiring after |
| Accessibility pass: keyboard navigation, contrast both themes, CJK/symbol font fallback (accesskit already enabled) | M | 🖥️ Visual check |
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
- Concrete hot spots found by audit (2026-12-17), each 📊 before/after:
  per-attr linear spec scans in catalog
  (`catalog.rs:207,518,541`); pak write/pack/unpack/merge
  all-RAM by signature (`pak.rs:509,565,600,1160,1255` — streaming
  variants exist in-file); scan/audit `by_index` local-header seek per
  entry incl. ~546k skipped binaries (`pak.rs:291`), typed deep-clone
  just to count (`scan.rs:251-324,724-826`), `unknown_row_shapes`
  alloc+linear-contains per row (`scan.rs:714-717`); conflict scan
  retains every file of every mod in BTree+SipHash with `format!` keys
  (`conflicts.rs:109,215-237`); archive Guard NFC+lowercase+join per
  entry, no ASCII fast path (`archive.rs:73-131`); cfg O(n²) parse +
  triple-lowercase analysis (`cfg.rs:198-201,560-618`, plus case-merge
  correctness note `cfg.rs:221`); `novel_shapes()` formats before
  deduping, 61 sites (`adb.rs`/`formats.rs`/`material.rs`), registry
  linear scan (`formats.rs:802`); Lua missing-refs lowercases every
  Scripts.pak entry (`lua.rs:127`); icon lookup linear + DDS decode per
  call on render path (`model.rs:1047`, `services/icons.rs:77-90`);
  GUI per-frame: config doc hashed ≥4×/frame + dump 2×
  (`pages/config.rs:387,485,1160,1552`), clean-state form rebuild in
  `has_unsaved` (`pages/mods.rs:244-256`), lang indices cloned/frame
  (`pages/lang.rs:71-74`), merge conflicts rescanned/frame
  (`pages/merge.rs:76`), material novel-shapes/sub-names recomputed
  (`pages/materials.rs:242-275`), entities filter uncached
  (`pages/scripts.rs:492-533`), completions 3×/frame
  (`pages/scripts.rs:259,357,364`). Each has an in-repo cached
  precedent; fix opportunistically, measure the big ones.
- Binary-size experiment: `opt-level = "s"` vs `3` + fat LTO,
  size against perf timings. Keep `panic = "unwind"`
  (`catch_unwind` job isolation).

## Tier 6 — Code health

### Bug debt found 2026-12-17 (hunt; fix before refactors above)

| Item | Effort | Notes |
|---|---|---|
| Reload/rescan discards unexported edits without guard (`settings.rs` reload_all, `app.rs` rescan_mods; also auto after Install/Restore jobs) | M | Confirm-discard gate or preserve dirty mods; reconcile `unexported` |
| Index remap incomplete after trash/rescan: scripts/modal/pending/icon-cache indices stale, wrong-mod actions, possible panic | M | Route trash through remap with pre-delete ids; remap every index field; verify target before success toast |
| Materials/Files/ADB load lifecycle: `loaded_source` set before spawn, job results carry no source/token, edits during load overwritten | M | Token in JobMsg, set loaded only on matching success, guard detail while loading (see twin-plumbing item) |
| Discard-confirm clears all editors/forms regardless of pending action, flags cleared before action succeeds | M | Clear only what the specific PendingDiscard overwrites, after success; drop same-target exemptions |
| Mod form applied before validation; export with duplicate id writes into other mod; export completion clears edits made during export | M | Validate incl. duplicate id first; dirty-generation snapshot at export start |
| Related-item/lang jumps don't update `item_source`: edit/delete target wrong mod | S | Lookups return (source, item) |
| Silent `spawn_job` refusals (empty trash, skin, audio, merge, icon replace) | S | Toast busy or disable buttons while busy |
| Folder name ≠ manifest `modid` split-brain: export/delete act on manifest-id folder | M | Decide canonical identity; warn/fix on scan |
| Incomplete mod load silent, export prune deletes previously-good pak (`pak.rs` map_entries, `services/items.rs`, export prune) | M | Load diagnostics; export refuses/confirms on incomplete load; sequential vs parallel completeness must match |
| Export destination collisions overwrite earlier paks (`data.pak` staged vs loose, bare vs `English/` Dialog voiceovers, sanitized-stem collisions) | M | Detect duplicate destinations across phases, error or merge deliberately |
| Starting-inventory-only export is a silent no-op and prunes old pak | S | Pack staging whenever preset table written |
| Failed staging cleanup resurrects deleted rows (table merge into leftover staging) | S | Propagate cleanup failure or write tables fresh |
| Multi-mod archive install partial + same-modid roots overwrite (see archive atomicity below) | S–M | Validate/dedupe before placing |
| Merge execute trusts stale plan: missing entries vanish, bad winner index panics, FNV-only identical check | S | Re-validate at execute, size+hash |
| Corrupt manifest load resets to defaults (save now refuses to overwrite an unparseable manifest; unknown fields patch-preserve) | M | Surface parse failure on load instead of the folder-name fallback |
| Failed export leaves unrecorded paks never pruned; localization export deletes user files in `<Lang>_xml/` | S | Record exported-so-far; delete only generated files |
| `save_mod_config` drops bind/command/comment lines, `;` in value truncates | M | Preserve via CfgDocument (empty-save clearing fixed 2026-12-17) |
| Bundle clone: id collisions across classes, rewrites unrelated text, 50-cap silent truncation | M | Remap per (class,id), reference attrs only, surface truncation |
| cfg parser: `key = --flag` eaten (spacing-dependent), apostrophe swallows comment, case-variant merge, BOM/non-UTF8 | M | Position-based marker rule, paired-quote only, lossy decode |
| Numeric attrs silently change (`1e-400`→0, `-0`→0, buff `5e999`→inf→1.0, junk dropped) | S | Reject non-finite/underflow, full-segment match |
| Scan misreports: rootless command fragments = parse failed, lua/cfg unchecked, mid-pak error discards partials, nonexistent root = success | M | Fragment fallback, syntax check, keep partials, error on missing root |
| CLI arg inconsistencies: extra args ignored (`--settings`/`--version`/`tex info`), audit filters ignored + exit 0, tex exit 2 vs 1 | S | Arg-matrix tests, unify exit codes (positional typo fixed 2026-12-17) |
| Parallel/collect silent failures: panicking chunk rows vanish, nonexistent collect root = empty success | S | Propagate/count skipped |
| Lua entry template injection (unescaped mod id/name), LoadScript refs match comments/strings | S | Escape/validate, scan outside strings/comments |
| Unknown config keys/version downgrade on save (corrupt-file backup done 2026-12-17; unknown keys still dropped) | S | Preserve unknown keys verbatim |
| Simplification, big: one `SourceGate` state+load flow for Materials/Files/ADB/Scripts; page list/detail scaffold; settings rows as table; CLI/GUI shared conflict/export logic; four XML renderers → one (below) | M–L | Measured 2026-12-17: PageSource unification −40 LOC, SettingsForm alias −91 LOC in pages/mod.rs; remaining twin plumbing ~85 lines + toolbar/detail patterns per page |

| Item | Effort | Notes |
|---|---|---|
| Archive-extraction hardening review: tar/7z symlink/hardlink containment, zip-bomb ratio limits, temp-dir + atomic move | M | Security-relevant; regression test per case. Highest in this tier |
| Cross-platform path tests: case-insensitive FS, Windows reserved names (`CON`, `NUL`), long paths, NFC/NFD collisions | S | Cheap insurance |
| Perfect round-trip for everything parseable: Lua, `.ent`, `.mtl`, `.adb`, Prefab, `.cdf`, blend spaces, command lists, animation JSON, Skald, GameXml registry, cfg, localization XML, manifest, table XML (detail below) | L | Parse→serialize→parse identity everywhere; byte-level fidelity where feasible. Editors flag lossy shapes until then |
| Per-page state structs (`PageCtx`); split giant page functions and `scan_paks` CLI module, one page at a time behind egui_kittest smoke tests | M | Pure refactor; do opportunistically when touching a page |
| Split largest files (`app.rs`, config page, `cfg.rs`, `adb.rs`, `editors.rs`, `scan.rs`) into module directories | M | Pure moves; same opportunistic rule |
| Full typed error kinds replacing `Error::Msg(String)` catch-all | M | Only when a caller needs to match on kinds |
| Export plan shares discovery with export: `export_plan` re-derives stems/localization/voiceover/loose inclusion (`services/export.rs:41-156` vs pack fns), honesty test covers only items+localization (`services/mod.rs:316-355`) | M | One `export_sources()` both consume; extend plan-match fixture (voice+loose+icon+starting inventory). Dry-run lying is worse than none |
| Dirty-state single source: `has_unsaved` vs `recovery_dirty` disagree (materials/files excluded from recovery, `app.rs:825-935`), discard-clearing hand-rolled (`app/modal.rs:316-368`) | M | One `dirty_sources()` driving quit-guard/recovery/discard + test matrix; data-loss surface |
| Settings toggle boilerplate: one bool still touches config load/save/`--set`/settings row/autoload sites (`user_config.rs`, `pages/settings.rs`) | S–M | `SettingsForm` is now a `UserConfig` alias; remaining win is a field-table macro (precedent `image.rs:322-335`) + settings rows as table (precedent `pages/textures.rs:95-120`) |
| Materials/Files/ADB twin plumbing: load-source, pending gate, save toasts, toolbars (`materials.rs`, `files.rs`, `adb.rs`) | M | Source enums unified into `PageSource` 2026-12-17; remaining ~85 lines: resolve+toast mechanical first, pending gate last (selector semantics). Load lifecycle needs a source/generation token in job messages (stale results misattribute entries) |
| Four XML renderers → one: `xml.rs:182`, `formats.rs:62`, byte-identical `material.rs:494`/`adb.rs:889`; `Element`≡`XmlNode` deep-clone conversions, `clean_node` ×3, typed `serialize()` clones tree before rendering | M | `render_into(indent, skip_underscore, mixed_text)` + `escape_xml_into`; byte-output fixtures per format first |
| CLI dispatch testable: `ScanFilter` in binary crate, 0 tests, duplicated ext extraction (`main.rs:204-250,238-240,425-433`); `--settings`/`--export-plan` ignore extra args | S–M | Pure `parse_args -> Command` + integration tests like `tests/tex_cli.rs` |
| Core `Forge` owns GUI strings: every headless `Forge::new` parses 17 locale files (~469 KB) + creates config dir (`services/forge.rs:16-40`, `localization.rs:130-195`) | S–M | Move `UiStrings` to GUI `App` or lazy-load; only real core→GUI leak |
| Texture dispatch duplicated GUI/CLI (`pages/textures.rs:142-259` vs `tex_cli.rs:89-185`, two direction enums); audio scan filter ×2 | S–M | One core `tex::run(...)`; GUI/CLI become formatters |
| Archive install atomicity: roots placed sequentially, partial failure unreported, same-modid roots overwrite, enable step GUI-side + swallowed (`archive.rs:298-380`, `pages/mods.rs:202-207`) | S–M | Validate all roots/dests before placing; enable in core outcome |
| Fault-injection tests: export mid-sequence failure, install-over-existing swap, dirty-XML clone/extract, save/export error paths | M | Pin behavior before export/install refactors above |
| GUI widget non-adopters: manual ComboBoxes `combo_value` covers (`pages/items.rs:50-78`, `lang.rs:21-38`, `scripts.rs:21-36`, `config.rs:1520-1540`, `app/modal.rs:51-69`); undo/redo toolbar ×3 (`config.rs:309-345`, `editors.rs:504-570,826-866`); filter-cache ×4; `attr_rows` remove-dance ×7 + dead allocating `id_prefix` (`materials.rs:18-37,298-436`); pre-cloned `labels[N]` arrays ×4 (`editors.rs:347-408` etc.) | S–M each | ~45+55+50+45+30 lines; precedents already in `pages/widgets.rs` |
| CI YAML dedup: plain-vs-packaging condition ×9, apt deps ×4, cache ×4 (`.github/workflows/build.yml`, `coverage.yml`) | M | Composite setup action + `mode` job; own change with a Testing run, touches release gating |
| Dead pub API sweep: `adb.rs:419-430`, `formats.rs:751,995-1019`, `material.rs:304` (definition-only, `publish=false` hides from dead_code) | S | Delete, or one test each if deliberate Tier-3 editor API |
| Constants/helpers bundle: KCD2 app id ×3 (`conflicts.rs:11`, `steam.rs:7`, `pages/mod.rs:676`), FNV-1a ×3 (`pak.rs:429`, `model.rs:1012`, `pages/widgets.rs:5`), `paths::data_dir` bypassed by `join("Data")` ×6 | S | One home each |
| `Error::msg` prefix helpers (extends typed-errors item): repeated prefixes in archive/pak/mods, `Msg(Cow<'static,str>)` for literal sites, `tex/convert.rs:53-55` discards typed kinds via `to_string()` | S | No new kinds needed |
| Coverage as trend: weekly job flags core-coverage drop beyond threshold | S | Reporting exists; alerting doesn't |
| Valid RAR seed fixture for cargo-fuzz archive corpus | S | Needs a real RAR sample |

### Perfect round-trip for everything parseable

Goal: anything ModForge can parse, it can write back without loss —
Lua, `.ent`, `.mtl`, `.adb`, Prefab, `.cdf`, blend spaces
(`.bspace`/`.comb`), command lists, animation JSON, Skald
quest/dialog `Database`, the GameXml registry roots, cfg,
localization XML, `mod.manifest`, and table XML (typed rows and
STORM). Two bars, in order:

1. **Semantic identity (required):** parse→serialize→parse yields an
   equal model, and an unedited file re-saved from any editor is
   equivalent to the original. No element, attribute, row, or text
   silently dropped, moved, or re-typed.
2. **Byte-level fidelity (where feasible):** unedited re-save is
   byte-identical — comments and processing instructions, whitespace
   and indentation, attribute order and quoting, mixed text and
   interleaved unknown children in original position, encoding/BOM/
   CRLF, trailing newline, numeric formatting (`1.192093e-07` stays
   that, not `0.0000001192093`), entity spelling. Edited regions may
   normalize; untouched regions must not.

Current state: typed parsers (`.adb`, `.mtl`, `formats.rs`) and the
generic XML editor round-trip *semantically* on known shapes —
unknown elements/attributes are preserved, but comments, mixed
text, and interleaved unknown children can move or vanish, and
serialization emits canonical layout (tab indent, self-closing
leaves, `us-ascii` declaration). cfg preserves comments and line
shape but normalizes spacing/markers; `save_mod_config` patches
settings into the existing document (binds/raw/comments survive,
unedited file byte-identical, non-UTF8 refused). Lua is plain
text: pak reads are strict UTF-8 (no lossy mangling on save).
Manifest save patch-preserves unknown fields/elements and leaves
an unedited manifest byte-identical. Export carries unrepresented
pak entries forward (see GUIDE) and preserves an unedited
localisation pak byte-for-byte; edited localisation/table XML
still regenerate from models, so their original layout is lost.
Duplicate table rows and unknown children of flat rows survive
load/export (duplicates into `_dup` paks).

Per-format gaps to close:

| Format | Gap |
|---|---|
| Lua / `.ent` | Guarantee byte-exact save (encoding, CRLF, trailing newline); `.ent` structural edits patch in place, not re-serialize whole tree |
| `.mtl` / `.adb` | Comments/PIs, mixed text, interleaved unknown children in position; declaration/encoding preserved, not forced `us-ascii` |
| Prefab / `.cdf` / blend / commands | Same XML fidelity; rootless command fragments keep fragment form |
| Animation JSON | Key order, trailing commas, number formatting, unknown keys with values |
| Skald / GameXml registry | Ordered children/text at graph scale without deep-clone blowup; unknown sections in position |
| cfg | Byte-exact unedited lines (spacing, markers, BOM/non-UTF8); see cfg bug-debt row |
| Localization XML | Edited table still regenerates (row order, unused cells, comments lost in the generated table; other pak entries carry, unedited pak byte-preserved): only edited rows rewritten |
| Manifest | Edited save loses comments/formatting (unknown fields/elements patch-preserved; unedited byte-identical) |
| Table XML / STORM | Root/group attributes and non-row children, comments, row order normalization; verbatim ids/numbers, sparse enums (duplicate rows + unknown row children now preserved) |

How: one ordered, trivia-preserving XML tree (children, text,
comments, PIs as nodes; attribute order kept) under all XML
formats instead of per-format `clean_node`/renderers (see
"Four XML renderers → one" above — do that first, byte-output
fixtures per format). Typed models project from that tree and
write edits back into it rather than serializing from scratch.
JSON/cfg get the same treatment at smaller scale (ordered keys,
raw tokens).

Verification: corpus round-trip tests over vanilla samples — the
`--scan-paks --audit-unused` corpus is the fixture source: every
parseable file in a full game install must satisfy bar 1, and
bar 2 diffs are counted/reported per format until zero (or
explicitly waived per shape). Fuzz round-trip (existing seeded
parser fuzz) extended to serialize→parse identity. Until a format
is perfect, its editor detects lossy shapes on load and warns
before save (novel-shape reporting already exists — extend it to
"this save will drop/move X"), and clone/extract always copies
original bytes, never a re-serialization.

Staged order: (1) lossy-shape detection + editor warnings and
byte-exact Lua/`.ent`/cfg saves; (2) shared trivia-preserving XML
tree + renderer unification; (3) `.mtl`/`.adb`/Prefab/`.cdf`/
blend/commands on it; (4) Skald/GameXml/table/localization/
manifest; (5) animation JSON; corpus diff report each stage.

> **Footnote — XML comments are their own sub-item, not a detail
> byte fidelity gets for free.** Parsers currently drop them, and
> preserving them is where the bugs/edge cases concentrate:
> comments inside elements, adjacent to attributes, before/after
> the root, conditional-like content, invalid `--` inside a
> comment, and comment-vs-text ordering. Editors that move, clone,
> merge, or delete nodes must carry attached comments with them
> (and decide what happens to a deleted node's comments), and
> clone/merge must preserve them like any other content. Stage it
> explicitly: (a) count comments in the audit corpus per format so
> the scale is known; (b) comments as ordered trivia nodes in the
> shared XML tree, parse + write, with corpus/fuzz round-trip
> tests for every position above; (c) editor/merge attachment
> rules + lossy-shape warnings until (b) lands. Until then, a
> save that drops comments must say so — never silently.

Deliberately not planned: `.properties` config migration (churn
until a key must change incompatibly — that change is the trigger,
not before), pedantic/nursery Clippy wholesale (selective lints
only), mmap pak reading (`unsafe_code = "forbid"`).
