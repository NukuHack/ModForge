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
| 🎮 Validate the shipped PTF converter in game (below) | S | Converted mod loads *and applies*; delete-all-rows question answered |
| Real binary `.tbl` writer: format largely reversed 2026-12-31 (below), inspector + `--tbl-info` + validate structural check landed; writer still blocked on column order/hash evidence | L | 🎮 Only route making a vanilla-named override certainly apply; also load-time optimisation |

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
  (startup-crash risk). Shipped as the core checker behind
  `--validate` (loose + pak entries, dummy-row and table-XML
  checks too; GUIDE). GUI surface shipped 2026-12-21 (Check mod folder + import summary, read-only). Fix offer shipped core + `--fix-ptf` + GUI Check-mod-folder button (exact entries, backups; desktop eyeball owed): drop the `.tbl`,
  optionally clean dummy empty-id rows, re-pack; show exact
  entries first, never rewrite silently.
- Converter shipped (core + `--convert-ptf` + Check-mod-folder
  convert offer; GUIDE): whole differing rows only (Warbox "Save
  Patch" entries-differ shape; attribute-level patch semantics
  undocumented in every source checked — Warbox README, official
  wiki mirror, community guides — so never emitted). Removal of
  vanilla rows is likewise undocumented: keep-full by default
  with removed rows named, `--removals drop|refuse` explicit.
  Converter open question stays: can a patch express deleting
  every row (the exclusivity-removal case), or is a zero-row
  patch ignored? Until answered in game, delete-all tables keep
  their full override with a named warning under every policy
  except `refuse`.
- Binary format research (2026-12-31, all 390 `.tbl`/XML
  pairs in a real `Tables.pak`; no public format document
  found — web `.tbl` sources describe unrelated formats):
  28-byte header = u32 version (3 everywhere), u64 schema
  hash (196 distinct; equal schema ⇒ equal hash), u32
  table version (= XML group `version`, 390/390), u32 row
  count, u32 string-blob bytes, u32 string count; then
  fixed-size rows; then a deduplicated NUL-terminated
  UTF-8 string blob (no empty string; blob strings ⊆ XML
  attribute values bar one encoding variant). Rows are
  C-struct fields in game-code order: `i32`/`f32`/
  bool-as-`i32`, `u64` string-blob offset, 16-byte
  Windows-layout GUID, alignment padding. A naive
  schema-driven encoder (XSD column order/types from the
  shipped `schema0.xsd`, hash copied from the vanilla
  header) reproduced **83/390 byte-identically**; the rest
  fail for named reasons, which are exactly the writer's
  missing evidence: (1) binary column order ≠ XSD
  attribute order for some tables (e.g.
  `actor_action_fragment_id_mapping`: binary
  id,type,fragment,bool vs XSD id,fragment,type,bool) —
  the true order lives in game code, not shipped data;
  (2) 182/390 tables (animation/combat/…) have no schema
  in the shipped XSDs at all; (3) schema-hash derivation
  unknown (not FNV-1/1a-64 of table/group name or column
  list; copying needs a vanilla header per table);
  (4) absent-attribute defaults are not always zero/empty
  (some tables carry GUIDs the XML omits — XML and `.tbl`
  are not always the same generation); (5) empty/absent
  string offset convention unproven (blob holds no empty
  string to point at). Until (1)–(3) have evidence, no
  writer: a guessed table that loads wrong is worse than
  XML-only. Landed instead: `modforge-parse::tbl`
  inspector, `--tbl-info [--json]`, and `--validate`
  `invalid-binary-tbl` errors for structurally
  inconsistent non-empty tables (unknown version not
  flagged).
- Mitigation already shipped: export generates no 0-byte `.tbl`
  shadow for vanilla-named tables and a loose one no longer packs
  (patch tables keep the shadow pending validation 2).
- 🎮 Validation still owed: (1) does XML-only vanilla override win
  over the vanilla `.tbl`, per table (loading ≠ applying)? (2) Is
  the 0-byte `.tbl` beside `__<mod>` patch tables needed, or dead
  weight export can stop emitting? (3) Does the dummy empty-id row
  alone break loading? (4) Do other vanilla tables crash the same
  way, or only ones without a vanilla `.tbl` counterpart? (5) A
  `--convert-ptf`-converted mod loads *and its patch rows apply*
  (changed + new rows visible in game); (6) delete-all: does a
  zero-row `__<mod>` patch delete every vanilla row or get
  ignored (test on perk2perk_exclusivity with a throwaway mod —
  the converter refuses to guess this until answered)?

## Tier 2 — Headless CLI

The GUI covers these; scripts/CI can't. `--scan-paks`,
`--export-plan`, `--export`, `--export-preset` (+ save/list/delete), `--list-mods`, `--conflicts`, `--validate`,
`--settings`/`--set` and `tex` exist; the rest of the mod
lifecycle doesn't.

| Item | Effort | Gate / done means |
|---|---|---|
| Copy `modding_eula.txt` into new mods: landed 2026-12-30 as copy-if-found (GUIDE Export) — requirement unproven (tools generator copies it, official manual-install list does not require it), verbatim only, never fabricated, setting toggle, named when source missing | S | 🎮 Confirm requirement against current official tools |
| Pak size splitting on export: landed 2026-12-30 (GUIDE Export) — opt-in setting + `--pak-split-mib`, Data paks only, deterministic `-part<N>` (zero-padded 10+), oversize entry named, foreign part never clobbered, validate `incomplete-pak-split`; kcd-toolkit PAK Builder precedent | M | 🎮 Split paks load in game |

## Tier 3 — Editors and coverage

Parsers are done for almost everything (`--scan-paks
--audit-unused` on full game data flags only genuinely novel
shapes); what's left is editing UX per family. Generic XML
view/edit/clone already works via the Browser raw file section, so
bespoke editors must beat that to justify themselves.

| Item | Effort | Gate / done means |
|---|---|---|
| Blacksmith recipe-builder wizard: landed 2026-12-30 (GUIDE) — Recipe builder page + `--blacksmith-recipe` JSON CLI generating Document sketch + `BlacksmithRecipes` + perk + perk_script (+ `perk_recipe` when a template carries one) + `ui_nm/ui_in_recipe_*` rows as patch tables, vanilla template clone shape-for-shape from loaded game data (registry-minimal fallback warns), ingredient/product picker over the loaded pool (no autoload, manual ids always), live validation + dry-run plan naming every row/file/key, collision/invalid-ref errors named, English localisation default with per-language overrides or copy-to-all, apply with snapshot rollback in memory / folder backup + export + folder checker + rollback headless, provenance file. Gap vs KCD2 Recipe Builder 0.2 by jigsawpizzle credited; its unlicensed bundled JSON not used. Remaining: 🎮 generated bundle applies in game (sketch teaches, forge lists/crafts; exact vanilla attribute/child spellings unverified without game data — template clone is the mitigation), 🖥️ wizard GUI eyeball | L | 🎮 Generated bundle applies in game; 🖥️ GUI eyeball |
| DDS handling hardening + texture replace/compare/cross-links (detail below): browse/preview/clone/convert landed as the Browser Textures kind, cross-links both ways, replace in place, compare, bulk export and list thumbnails (2026-12-31, detail below) landed | M | 🖥️ GUI eyeball on real Data; 🎮 replaced texture loads in game. Depends on existing tex engine, not a new codec stack |
| Prefab / `.cdf` editors: landed 2026-12-30 as the typed delta over generic XML in Browser Files (object/attachment rows, safe field edits, clickable model/material/texture refs, scene warnings; GUIDE) — a separate kind did not beat the raw Form tree \| Text both already had. Remaining: GUI eyeball on real prefab/.cdf data | M each | 🖥️ GUI eyeball |
| BehaviorTree / level-Objects / database-table / Mannequin-companion editors: landed 2026-12-31 as the same typed delta over generic XML in Browser Files (named rows, safe present-attribute field edits, clickable refs, duplicate/transform/shape warnings; no new Browser kinds; GUIDE). Remaining: GUI eyeball on real BehaviorTree/level/database/Mannequin data; deeper structural editing only if the delta proves painful in use | M each | 🖥️ GUI eyeball |
| Skald quest/dialog graph editor: MVP landed 2026-12-31 — read-only graph in Browser Files (entry + identified Nodes/Elements/Dialogue nodes, edges only on reference attributes naming a same-entry node, pan/zoom/search/select, detail panel with safe identity field edits; no structural graph editing; GUIDE). Remaining: GUI eyeball + real Skald corpus to prove node/edge spellings (none available here, so extraction is deliberately conservative), structural editing only if the MVP proves painful | L | 🖥️ GUI eyeball + real data |
| More `.xsd`-derived editors + schema validation beyond item.xsd: schema validation landed 2026-12-30 (GUIDE) — generic engine (elements/complexTypes/attribute types+use+fixed/simpleType enumeration+range+length; pattern named unverifiable), `--validate` checks table XML against schemas the mod ships (declared location or stem match, named errors, unknown-attr warning), `--xsd-list` discovery in game `Data/`+paks, `--xsd-check` one document. Editor surface landed 2026-12-31: Files-detail **Load schema form…** (explicit, worker discovery in loaded index + game folder, declared location else stem match) renders schema-declared elements as typed fields (enum/boolean/numeric/text, required Add, live enum/range validation identical to `--validate`, unknown attrs preserved, trivia-safe single-attribute edits, 50-row cap named). Remaining: 🖥️ GUI eyeball and 🎮 real game schemas beyond item.xsd exercised (none in repo; synthetic fixtures only) | M | Schema-driven, not hand-written per file |
| Parse `.gfx` / `.bk2` (binary payloads): read-only header metadata landed 2026-12-30 (Files preview + `--validate` header check; GUIDE). Remaining: any decoding/playback, if ever | M | 🎮🖥️ Real .gfx/.bk2 eyeballed; decoding needs its own justification |
| Model export MVP: stage 1 landed 2026-12-30 — `.cgf`/`.cga` (`.skin`/`.chr` same path, rigged warning) → GLB / Open in Blender via an external converter, Browser Files actions + `--export-glb` + Settings paths (detail below). Remaining: 🖥️ real-model verification | M | 🖥️ Real model opens in Blender with materials/textures; converter discovery + failure states clear |
| Rigged model export: stage 2 landed 2026-12-31 — `.cdf` CA_SKIN multi-part → part GLBs + generated Blender script (proxies segregated, duplicate armatures merged), `.skin`/`.chr` skeleton resolution, provable UV injection, unproven shapes warned by name (detail below). Remaining: 🖥️ real character/animal verification | M–L | 🖥️ Character/animal opens rigged in Blender; proxies segregated, duplicate armatures merged |
| Blender → KCD2 round-trip: landed 2026-12-31 (detail below) — generated add-on/script (explicit install only) exports FBX static / DAE rigged + sidecar manifest, `rc.exe` discovery (Steam/official-tools, detect-never-redistribute), bounded compile to loose `.cgf`/`.skin`+DDS+`.mtl` slot order+`.cdf`, helper/physics grafting when provable else named warnings, Windows-first/Wine-unproven wording, fake rc/Blender tests. Remaining: 🎮🖥️ real rc/Blender/in-game verification | L | 🎮🖥️ Edited static and rigged models load and behave in game, helpers/physics included |
| Native (ASI) mod awareness: recognition/config landed 2026-12-30, packaging for distribution landed 2026-12-31 (`--native-package`: exact-contents dry-run, layout manifest, KCSE disambiguation, round-trips through `--native-install`; detail below) | M | 🎮🖥️ Windows game install with a real ASI mod; no building/hooking |
| Framework authoring support: validation/scaffolding landed 2026-12-30 (detail below); runtime stays detect-and-link-out | M | 🎮 Authored pack/patch loads in game with framework installed |
| HotPak hot-reload integration: landed 2026-12-30 as feeding only (GUIDE Mods) — opt-in Settings toggle (off default, dev-only labelling), explicit Detect, `Paks=` shown + whole-value point at an exported pak with confirm naming old value + `.modforge.bak`, log tail verbatim, copy-path, link-out, `--hotpak/--hotpak-point`; list separator unproven upstream so never appended. Remaining: 🎮🖥️ Windows running-game reload eyeballed; multi-pak append if upstream documents the separator | S–M | 🎮🖥️ Windows, running game, HotPak installed; runtime mounting stays HotPak's, never ported |

### DDS page and DDS handling

Done-partial: the unified Browser's **Textures kind** covers
browse/preview/clone/extract/convert-out — Files body preset to
`dds,dds.*`, decoded preview with the split set assembled in memory
from pak or loose parts (colour main previewed, alpha companion
reported, alpha-only sets preview the alpha), dimensions/part count,
Save as PNG, whole-set clone/extract with overwrite confirm, hex
preview of the raw part. The KCD Texture Exporter/Importer page +
`tex convert`/`tex import`/`tex info` CLI still own TIFF/PNG ⇄
split-DDS conversion with format profiles, gloss split/merge and
batch mode (GUIDE, not duplicated here). GUI eyeball on real Data
still owed.

Still missing from the original page sketch:

- Preview depth: landed 2026-12-30 — checkerboard alpha,
  zoom/pan (drag/scroll, Fit/100%/percent, nearest past
  200%), channel view R/G/B/A, mip-level selector,
  format/BC/sRGB + mip count + novel/odd header notes +
  set diagnosis in the preview note, one row per split set
  in the list (Files kind keeps parts individually).
  List thumbnails landed 2026-12-31 (below).
- Import/replace texture in place: landed 2026-12-30 —
  PNG/TGA/TIFF/JPEG, BC encode by profile (destination suffix,
  manual override), mip generation, split (`.1…N`/`.a`) or
  combined output matching the existing set by default,
  encode-then-confirm plan naming every write/overwrite/
  stale removal, originals backed up first, pak/base-game
  sources clone-then-replace into the chosen mod (never
  written over). Convert/export beyond PNG landed same day:
  detail Save as PNG/TGA/TIFF through the shared exporter
  (gloss merge, normal float packing), TGA on the converter
  page and `tex convert --tga`, TGA/JPEG import everywhere.
  🎮 replaced texture loads
  in game; BC4/BC7 encode quality vs `rc.exe` still the
  in-game comparison below.
- Compare vanilla vs mod: landed 2026-12-30 — side by
  side / blink / slider in the preview viewport, shared
  channel/mip/zoom, format/dimensions/mip + set-size diff
  line, other index collected on the deliberate click and
  cached (Files-kind index reused when it matches).
  Bulk landed same day: Browser filtered-selection export
  (PNG/TGA/TIFF, progress, continue-on-error, existing
  skipped, summary counts + named failures); folder batch
  both directions was already the converter page. Remaining
  bulk shape: bulk replace/import matching a folder of
  images onto existing sets (one confirm plan for many
  sets, backup layout per set) — deferred until wanted,
  the single replace + converter import cover the paths.
- Cross-links back: landed — the Textures detail **Used by**
  section lists item rows referencing the texture (`IconId`/
  `icon_id`/`.dds` attributes, stem-matched like icon
  resolution) and loaded materials referencing it (path-
  compatible, `.tif` source matches shipped `.dds`/split
  parts), clickable through the goto funnel. Only
  already-loaded kinds are searched (pointed mod + base-game
  items, loaded Materials), the section names its scope and
  qualifies the count when a kind is unloaded, and Load
  buttons widen the scope deliberately — nothing autoloads.
  Reverse index is stem-bucketed, built once per data
  generation/source from a parallel extraction, so lookup
  never rescans pools. Remaining: STORM-row icon references
  (no attributes to scan) and searching unloaded mods'
  items without full-loading them. (Forward links landed
  earlier: item `IconId` and `.mtl` texture refs jump to
  Browser Textures.)

**Handling hardening** (core, page-independent; S–M each, do the
first two before the page so preview/validation share them):

- Header parsing robustness: deterministic fuzz corpus shipped
  2026-12-21 (every truncation, header byte flips, extreme field
  values, seeded garbage/mutations through validator + decoder,
  never panics). Remaining: unknown-format reporting beyond the
  header checks (format detection now names unknown formats
  in preview/`tex info` notes; a validate finding for them
  still needs corpus evidence).
- Format detection shared by page/CLI/merge: landed 2026-12-30
  as the typed set unit (`tex::set`: part kinds, BC/sRGB/alpha
  from name+header, diagnosis, disassembly), reused by
  `--validate`, `tex info` and the importer. Merge still
  groups by name (its units are whole sets by construction).
- Thumbnail caching + lazy decode at base-game scale: landed
  2026-12-31 — index from central directories only, bounded
  cache + worker decode for the selected preview (2026-12-30),
  and list thumbnails: visible Textures rows only (virtualized
  list), smallest-mip (≤64) decode from the split main part
  alone (`.1..N` larger mips never read, no full-res decode
  for off-screen rows), worker batch with capped pending,
  bounded multi-entry LRU cache (128 entries / 4 MiB, failures
  cached as placeholders) with eviction measured on a
  synthetic 5,000-thumbnail scroll in tests. Remaining:
  🖥️ eyeball + eviction behaviour on real Data.
- `.dds.*` part assembly/disassembly as a typed core unit:
  landed 2026-12-30 (same `tex::set`; missing/extra/inert/
  orphan parts and mip sizes diagnosed, importer writes its
  disassembly). Page reuse lands with the preview-depth work
  below; merge/export packing still group by name.
- Validation: power-of-two dimensions where the profile requires
  it, complete mip chain down to 1×1 (or the game's floor),
  alpha companion present when profile expects gloss/alpha,
  warnings surfaced in page + `--validate` instead of
  failing silently in game. Shipped 2026-12-21: main `.dds`
  shorter than a header (128 B) warns in `--validate`/Check
  mod folder, loose + pak, from name+size alone; header checks
  followed the same day (magic, header/pixel-format sizes,
  zero dimensions, mip count beyond what the dimensions can
  hold, FourCC-less FourCC format, DX10 extension cut off or
  format-less) reading only a 148-byte prefix per texture,
  loose + pak in one filtered pass. Split-set internal
  consistency followed the same day (`incomplete-dds-set`
  warning, loose + pak, cross-origin suppression): main
  payload must be a declared-chain tail, shipped parts
  exactly their mip's size, extra/inert parts named,
  missing parts warned only when part of the chain ships,
  shipped alpha companion valid at colour dimensions.
  Remaining, evidence-gated: power-of-two where a profile
  requires it (no profile encodes POT today; NPOT UI
  textures are legit — needs a vanilla-corpus scan by
  suffix/split presence before flagging), alpha companion
  *absent* where expected (opaque textures legitimately
  have none; gloss can come from material settings the
  checker does not read), and chain completeness to 1×1
  (a shorter declared chain is legal DDS; the game's floor
  is unknown). Main-only and parts-only overrides stay
  unflagged by design.
- Open format questions stay gated: BC5 `_ddna` UNORM vs SNORM
  (GUIDE) needs a real file/`tex info`; BC4/BC7 encode quality
  vs `rc.exe` output is 🎮 in-game comparison before claiming
  parity for replaced textures.

Order: header/format/assembly core → cross-links (landed;
read-only browse/preview/clone/extract/convert-out landed
with the Browser Textures kind) → replace/import + compare
+ bulk. Each stage useful alone; replace is the 🎮-gated one.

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

Current ModForge state: the Browser Files kind can extract/clone raw binary
models (`.cgf`, `.cgfm`, `.cga`, `.chr`, `.skin`) from paks,
`.mtl` materials are editable, split DDS textures can be assembled and
converted, and `.skin` parsing covers the chunk table plus
vertex-color hiding groups. The whole `CrCh` family (models,
companions, `.caf`/`.dba`/`.anm` animation and `.img` blends — all `CrCh` + version `0x746`,
bytes `46 07 00 00`, chunk count, table at `0x10`) now shares one
chunk-table parser (parse crate `crch`, also under `.skin`, model
export and compile grafting): Files detail shows the chunk table
read-only and `--validate` checks its bounds. Chunk payload
semantics beyond the names already relied on (mesh / material name /
vertex colors) and any geometry/animation decoding remain unproven
without a real-file corpus — that is the evidence a future stage
needs before naming more chunk types or previewing payloads. Stage 1 below landed 2026-12-30 (core
`model_export`, GUI actions, `--export-glb`, Settings paths; GUIDE
Files/Settings/CLI) with fake-converter tests only — no real converter
or Blender exists in the sandbox, so real-model/converter-version/
Blender verification is 🖥️ owed. Stage 2 landed 2026-12-31 (below) with fake-converter tests only.
There is still no geometry decoding or 3D preview; round-trip
compile (stage 3) landed 2026-12-31 (below), 🎮🖥️ unverified.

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

1. **Static GLB export (MVP) — landed 2026-12-30, 🖥️ verification owed.**
   Browser Files-kind actions "Export GLB…" and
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
   user files without confirmation. As landed: `.cga`/`.skin`/`.chr`
   share the `.cgf` path (rigged exports warn stage 2 is owed),
   companions `.cgfm`/`.cgam`/`.skina`/`.skinm` stage but never export
   alone, discovery is configured path → tools folders (bounded walk,
   so a dropped-in KCD2 Blender Toolkit folder is detected) → `PATH`
   names → well-known Blender installs, the converter runs bounded
   (no shell, timeout, captured output) and its `.glb` is located in
   the staging tree and validated before success. Embedded
   material-name extraction reads the MtlName chunk (type `0x1012`,
   unverified on a real KCD2 model) with a `.mtl`-path-string fallback.
   Texture/material resolution uses the loaded Files source only (a
   mod model referencing vanilla textures needs the base-game source);
   cross-source resolution is a possible follow-up if 🖥️ use shows it
   matters.
2. **Rigged export — landed 2026-12-31, 🖥️ verification owed.**
   `.cdf` multi-part characters, `.skin` and `.chr`: parse `CA_SKIN`
   attachments and the `<Model File>` skeleton reference, resolve the
   skeleton for loose `.skin` files (embedded `.chr` path → same-stem
   → referencing folder `.cdf` → only folder `.chr`; ambiguity named),
   convert each part through the stage-1 pipeline with skeleton +
   `.cdf` staged beside it (attachment `Material` honoured), inject
   missing `.skin` UVs into GLBs only when provable from the chunk
   data (one mesh chunk, one referenced UV-shaped chunk, vertex count
   matching the single GLB primitive; else a named warning), and
   import into Blender with an explicit generated script (never an
   installed add-on): proxies segregated into a render-hidden
   collection, duplicate armatures merged only when bone sets match.
   Character output is a folder named by the chosen stem (part GLBs +
   `modforge-import.py`); non-`CA_SKIN` attachments, unresolved parts
   and stale GLBs are named, never silent. Fake-converter tests only —
   no real converter/Blender in the sandbox. Remaining: 🖥️ a real
   character opens rigged in Blender (skeleton staging sufficiency,
   UV chunk shape on real `.skin`, script behaviour across Blender
   versions); a small add-on for material rebuilds only if that
   verification shows the script is not enough, installed only by
   explicit user action. Do not copy ModMaster's unauthenticated
   localhost IPC design without an auth/ownership story.
3. **Round-trip compile — landed 2026-12-31, 🎮🖥️ verification
   owed.** As proposed: generated Blender add-on/script (explicit
   install action only, never silent; differing add-on refused
   without overwrite) exports FBX static / DAE rigged plus a
   `modforge-model.json` sidecar (material slots in order, helper
   empties `slt_*`/`pck_ir_*`/`plc_*`/`sharpening_center`, physics
   proxies, textures, skeleton/inner path); official `rc.exe`
   discovery (configured → Steam-library/official-tools candidates
   → tools folders → `PATH`, detect-never-redistribute) and bounded
   compile (no shell, timeout, captured output, CrCh validation of
   the result) to loose mod files (`<mod>/Data/Objects/…`, existing
   export path ships them): `.cgf`/`.skin`, DDS textures, `.mtl` in
   slot order (differing rc material set kept + named), `.cdf`
   against the original skeleton, helper/physics chunk grafting
   from a supplied base model only when provable from chunk data
   else named warnings. Windows-first; a `.exe` rc off Windows
   runs only through explicitly configured Wine and the report
   calls that unproven. Fake rc/Blender tests only — no real
   Modding Tools/Blender in the sandbox. Remaining: 🖥️ real
   rc flags/output placement + Blender add-on behaviour, 🎮 static
   prop / weapon helpers+physics / rigged clothing in game. A
   native 3D preview inside ModForge remains a separate, optional
   step after GLB export is verified — the egui renderer cost is
   not assumed here.

Open questions / validation owed before calling any stage done:

- Converter version: ModMaster pins a specific build (the one the KCD2
  Blender Toolkit ships); upstream has moved on. Pin vs. track upstream
  only after comparing output on real KCD2 static, skinned and
  multi-part models (geometry, normals, UVs, weights, material slots,
  embedded textures, LOD/proxy handling).
- Which formats actually convert cleanly: `.cgf`, `.cga`, `.chr`,
  `.skin` are the plausible set; `.cgfm`/`.skina` are companions, not
  standalone exports; `.cax` turned out to be a `CAXCACHE` geometry cache, not CrCh (2027-01-02), so it is recognized-not-decoded, never a converter input. Animation export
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
  a whole toolbox of such mods, reviewed in full 2026-12-20.
  **Stance: do not port it.** It is actively maintained upstream
  (465 commits, 64 releases, last push 2026-12-16 with Sound
  Framework v1.5.0 the same day), most of it is engine-level native
  code a cross-platform Rust editor cannot and should not absorb,
  and a port would chase a moving target. Integrate at the
  data/authoring boundary, detect-and-link-out for the runtime.
  Classified inventory, so future evaluation starts from the map,
  not a re-read:

  - *Native runtime, link out, never port:*
    [TPVCamera](https://github.com/tkhquang/KCD2Tools/tree/main/TPVCamera)
    (third-person camera; successor to
    [TPVToggle](https://github.com/tkhquang/KCD2Tools/tree/main/TPVToggle),
    built on DetourModKit),
    [HenrySenses](https://github.com/tkhquang/KCD2Tools/tree/main/HenrySenses)
    (loot/object highlighting, ASI successor to LootBeacon),
    [EngineTweaks](https://github.com/tkhquang/KCD2Tools/tree/main/EngineTweaks)
    (inventory/map/journal freeze fixes),
    [HUDClock](https://github.com/tkhquang/KCD2Tools/tree/main/HUDClock),
    [OblivionLockpicking](https://github.com/tkhquang/KCD2Tools/tree/main/OblivionLockpicking)
    (minigame replacement, early development), and the two framework
    runtimes below. All C++ ASI plugins with INI config; several
    state a Steam-version requirement.
  - *Frameworks other mods author against — the integration surface:*
    [SoundFramework](https://github.com/tkhquang/KCD2Tools/tree/main/SoundFramework)
    ([Nexus](https://www.nexusmods.com/kingdomcomedeliverance2/mods/3860),
    [author docs](https://github.com/tkhquang/KCD2Tools/blob/main/SoundFramework/docs/MODDING.md)):
    a mod drops an INI pack into its own `SoundFramework` folder and
    gets custom sounds/voice lines (subtitles, lip sync, facial
    moods, replacements) without code; Lua surface still growing
    (`sfw_version`, play-voice-line-at-entity in v1.5.0).
    [AnimationFramework](https://github.com/tkhquang/KCD2Tools/tree/main/AnimationFramework)
    ([Nexus](https://www.nexusmods.com/kingdomcomedeliverance2/mods/3981),
    [author docs](https://github.com/tkhquang/KCD2Tools/blob/main/AnimationFramework/docs/MODDING.md),
    [cutscenes](https://github.com/tkhquang/KCD2Tools/blob/main/AnimationFramework/docs/CUTSCENES.md)):
    mods ship `<database>__<modid>.adb` Mannequin patches,
    `clipswaps__<modid>.xml` and `<stem>_controllerdefs__<modid>.xml`
    instead of whole databases/clip index; author tools in-repo
    (clip compiler, checker, action maker, mocap retargeting,
    Blender add-on) are invoke/link-out, not reimplement.
  - *Dev tool:*
    [HotPak](https://github.com/tkhquang/KCD2Tools/tree/main/HotPak)
    reloads a rebuilt mod pak in the running game (watch, diff,
    mount; Steam/GOG/Game Pass), still in development upstream.
    Runtime mounting is engine-level and stays theirs; the ModForge
    side is only feeding it (below).
  - *Showcase/data/Lua mods — test corpus, should open/edit/merge
    like any mod:* Sound packs
    [CriminalScum](https://github.com/tkhquang/KCD2Tools/tree/main/CriminalScum)
    and [MouthSoundBows](https://github.com/tkhquang/KCD2Tools/tree/main/MouthSoundBows)
    (INI + `.ogg` + text table, no code), Animation showcases
    [GestureWheel](https://github.com/tkhquang/KCD2Tools/tree/main/GestureWheel),
    [CutsceneExamples](https://github.com/tkhquang/KCD2Tools/tree/main/CutsceneExamples)
    and [TPVAnimations](https://github.com/tkhquang/KCD2Tools/tree/main/TPVAnimations)
    (`.caf`/`.adb`/`.bspace` data), Lua/data mods
    [LootBeacon](https://github.com/tkhquang/KCD2Tools/tree/main/LootBeacon),
    [TrueLight](https://github.com/tkhquang/KCD2Tools/tree/main/TrueLight)
    and [PizzleYanked](https://github.com/tkhquang/KCD2Tools/tree/main/PizzleYanked).
  - *Docs:* Warhorse's Lua scriptbind documentation (2025-01-14)
    hosted at
    [tkhquang.github.io/KCD2Tools/script_bind](https://tkhquang.github.io/KCD2Tools/script_bind/script_bind_2025_01_14/)
    — same `script_bind_2025_01_14` tree as the muyuanjin mirror;
    the Lua autocomplete table is generated from it (2,313 functions
    / 86 tables, up from 436 / 56 vanilla-only; GUIDE). A fresher
    docs drop only needs the generator re-run.

  What's actually missing in ModForge (integration, not ports):

  | Item | Effort | Gate / done means |
  |---|---|---|
  | ASI mod recognition/install/config: landed 2026-12-30 (GUIDE Mods) — scan of game root/`Bin/<build>/`(+`plugins/`/`scripts/`)/mod roots/`KCSE/Plugins`, layout + loader/duplicate/inert warnings, fragility + crash-attribution note, rename enable/disable with exact-path confirm, INI edit with comments preserved + `.modforge.bak` backup, `--native-mods/-disable/-enable/-ini-set/-install` (install only unambiguous zip layouts to exact destinations, never overwrites; other archives recognition-only), `native-binary` validate warning. Never build/inject/hook/execute. Packaging landed 2026-12-31: `--native-package <folder> <output.zip> [--kcse-mod <mod>] [--apply]` (exact contents + `modforge-native-package.json` manifest, refuses unknown/disabled/symlink content whole, never overwrites/executes; install plan skips manifest/root docs). Remaining: 🖥️🎮 eyeball + a real ASI mod on a Windows install; GUI archive install/package (CLI only today) | M | 🎮🖥️ Windows install with a real ASI mod |
  | Framework dependency detection: detection shipped 2026-12-21 in the checker (loose + pak shapes, evidence paths, GitHub + Nexus links in GUI check / import toast / `--validate` text+JSON; GUIDE). Remaining: warn if the framework is not installed (needs an installed-mods scan the folder checker cannot see); conflicts/merge treat patch files as non-conflicting-by-design (verified 2026-12-21: patch `.adb`/`clipswaps` dests are per-modid distinct, carried verbatim beside a whole database, regression-tested; no smart merge) | S–M | 🖥️ A framework-consuming mod (showcases above) recognised; no silent drop on merge/export |
  | Framework authoring validation/scaffolding: landed 2026-12-30 (GUIDE Validate) — Sound pack checks (referenced files/recordings/text keys, ranges, unknown keys named) + scaffold (GUI + `--scaffold-sound-pack`), Animation patch export (`--anim-patch`, only changed options/blends/sub-DBs vs vanilla, remove stubs, count/unknown warnings) + clipswaps/controllerdefs/patch-`.adb` validation, docs tracked at Sound v1.5.0 / Animation v1.2.0, runtime detect-and-link-out in the native list. Remaining: 🎮 authored pack/patch loads in game; GUI anim-patch surface (CLI only); warn-if-framework-not-installed needs the installed scan joined to validate | M | 🎮 Framework installed, authored pack/patch loads in game |
  | HotPak feeding: landed 2026-12-30 (GUIDE Mods) — detect (root/`Bin/<build>`/`plugins`/`scripts`, disabled counted), point `Paks=` at an exported pak (whole-value replace, confirm + backup; separator unproven upstream), log tail as reload status, opt-in + dev-only labelling, CLI dry-run/apply. Remaining: 🎮 export → in-game reload without restart, on Windows with HotPak installed | S–M | 🎮🖥️ Windows, running game; export → in-game reload without restart |
  | Showcase corpus: framework-consuming examples above join the round-trip/merge corpus when available (Sound INI+`.ogg` mod-root extras, Animation patch `.adb`, GestureWheel `.bspace`) | S | Corpus run counts them; open/edit/merge/export no-loss verified, not assumed |

Gate for any of this: 🎮🖥️ a Windows game install with a real ASI mod
(and a framework-consuming mod) to test recognition/install against.
Why not now: Tier 1–3 data-mod work first; native support done
half-way (installing DLLs ModForge cannot validate) is worse than
linking out, and upstream's release cadence means any deeper
integration must track their versions, not snapshot them.

### Merge at mod-limit scale

Reference, reviewed 2026-12-20:
[KCD2 Mods Merger with GUI](https://www.nexusmods.com/kingdomcomedeliverance2/mods/2894)
by ffregad18 (v0.03, MIT; credit in README/notices if any of this
lands). A Python/Tkinter tool that merges a folder of unzipped mods
into one bundle, aimed at the enabled-mod cap and load-order pain.

Already covered here, do not re-add: ModForge's Merge mods (GUIDE)
is the stronger merge — semantic item/config/text/icon merge with
per-key/attribute conflict picks, every file kind carried (textures,
scripts, audio, smart `.adb`, split-DDS as one unit), loose files
and pak entries alike, identical dedupe, manual/whatever/keep-all/
sum-by strategies, manifest generation, provenance file, originals
untouched, rollback on failure, deterministic folder order. The
reference tool's limits are not gaps: append-only XML merging (both
conflicting rows written, engine picks), textures/scripts
unmergeable, binary conflicts left to pak naming, existing paks
copied side-by-side with a folder-name prefix on collision.

What's actually missing:

| Item | Effort | Gate / done means |
|---|---|---|
| Merge order preset from `mod_order.txt` landed 2026-12-30 (GUIDE): whitelist semantics (unlisted = disabled), `#` whole-line/inline comments, folder/id entries case-insensitive, ticked-but-unlisted appended alphabetically with a note, missing/duplicate lines warned by name, preset reorders only (never ticks/unticks), installed mode only. `;;` comments are read defensively — the game claim is unverified, so a file using them warns by name and ModForge still writes `#` only; accepting `;;` only affects preset reading. Loadout apply fixed to the same whitelist semantics 2026-12-30 (GUIDE Loadouts): exactly the loadout is written, outside entries removed + named with `.bak` backup, comments kept, empty loadout = empty whitelist instead of deletion/alphabetical; no Workshop carve-out existed or was added. Remaining: 🖥️ preset eyeballed against a real `mod_order.txt`, the `;;` game claim itself stays unverified, and 🎮 empty `mod_order.txt` read as empty whitelist (not alphabetical fallback) unproven | S | 🖥️ Preset order is the order *whatever* resolves in |
| Detailed-merge remainders (2026-12-21): Lua without a vanilla copy stays whole-file + manual editor (no base to diff); pak-merge manual editor shipped 2026-12-21 for text-like entries (binary entries stay pick-only, no text seed); XML detailed merge renders through the base document trivia with inserted fragments carrying their comments (landed 2026-12-31; canonical fallback verified by reparse, manual editor verbatim) | M | 🖥️ Real InventoryPresets/Lua merges eyeballed on desktop; extend/shorten/glue cases from real mods |
| Folder-source merge + exclusion masks shipped 2026-12-28: Merge page source toggle (installed / folder), explicit Scan of `Source/<mod>/Data\|Localization` on a worker (no autoload), comma-separated wildcard masks (`_*`, `.*` default) applied on Scan, candidates ticked in folder order (select-all-except, ↑/↓/All/None/A–Z, one ticked = pak merge), skipped children listed with reasons (mask, not-a-folder, no manifest/Data/Localization, nested mods named, unsafe name via install staging's `safe_join`, symlink never followed, duplicate modid first-wins named), sources rooted at their own folders through the ordinary plan/conflict/bundle/check/output pipeline (install or output folder; output inside a source mod refused, beside the sources allowed), provenance without absolute paths, large-mod gate covers candidates, ffregad18 credited in README. Remaining: none known; archives in the source still need unzipping first (listed as skipped) | M | 🖥️ Real download folder merges on desktop (logic tested); nothing outside the source is touched |
| Merge output to a chosen folder shipped 2026-12-25: output-root picker creating `<modid>/` under it through the same export pipeline, non-empty/file/inside-game target refused (never overwritten), nothing installed or added to the loaded mods, plan/picks kept on failure for retry; bundle reopens via manifest load in tests. Merge form manifest fields shipped 2026-12-21 (author/version/description editable, empty = config/`1.0`/auto listing). Remaining: `created_on` — checked 2026-12-30, no authoritative format found (no game spec for the field; the reference tool's ISO 8601 UTC timestamp is its own choice), so ModForge keeps today's date-only value rather than adopting an unverified format; revisit only with a real manifest corpus or game evidence | S | 🖥️ Bundle produced outside the game folder reopens/imports cleanly on desktop (logic tested) |
| Localization fallback fill landed 2026-12-31 (GUIDE Merge): opt-in, off by default (Settings default + merge-page toggle/chain seeded from it), user-ordered chain always ending in English (appended when missing, unknown language refuses by name), fills only keys missing in a shipped language from the merged pools (no cascade, no invented languages), never overwrites a real translation (empty string counts), filled keys marked per language in plan + provenance. Remaining: 🎮 whether the game itself falls back for a missing key in the active language (if it does, this shrinks to non-English chains); 🖥️ toggle/chain eyeball |
| Pak priority control landed 2026-12-31 (GUIDE Export): opt-in loose-overrides-last (Settings `looseOverridesLast` + merge-page toggle seeded from it + `--loose-overrides-last`), loose Data files pack into `zzz_<modid>_loose.pak` instead of `data.pak`, toggling carries/prunes the other name, provenance records it, single-Data-pak refuses the combination, splitting keeps the `zzz_` prefix, `--validate` `loose-overrides-pak` warns naming patch-table/split/sibling interactions. No explicit pak-order list (zzz naming is the whole knob). Remaining: 🎮 prove `zzz_` naming actually wins within a mod and against other mods/`mod_order.txt`, and patch tables still apply; `sys_pakPriority` uninvestigated; 🖥️ toggle eyeball |
| Enabled-mod cap warning landed 2026-12-30 (GUIDE): Loadouts shows the enabled count, soft warning at ≥120 citing the weak evidence honestly (crash reports at exactly 128 enabled, 127 fine, from two users; the tool's ~150 empirical claim, other factors unknown), never blocks, select-for-merge offered. Threshold is conservative, not a pinned cap. Remaining: 🎮 cap reproduced/pinned per game version would let the threshold follow real evidence | S | 🎮 Cap pinned per game version |
| Post-merge validation before export shipped 2026-12-25: **Check merged result** builds the merged mod on a worker, exports it to a scratch folder under the config dir through the exact merge pipeline, runs the folder checker over that, deletes the scratch, and lists findings in the merge page keyed to selection/picks/id (stale-marked when any move); summary after the real export shipped 2026-12-21 (GUIDE). The check is optional, not a gate — forcing a throwaway export before every merge was not taken. Remaining: conflicts with mods outside the selection (Conflict Checker covers those separately) | S–M | 🖥️ Findings eyeballed in the merge page on a real merge (logic tested) |
| Merge analyze/build in the background shipped 2026-12-28: measured first on a synthetic 128-mod set (`crates/modforge-core/examples/merge_perf.rs`; release, sandbox: cold analyze 2.22 s = 0.81 s full load + 1.40 s plan, warm analyze ~1.35 s, build ~1.64 s — the build was a synchronous UI freeze). Analyze/Build/Check now run as worker jobs with a progress row (phase + done/total) and Cancel through a core progress sink (`plan_*_with_progress`/`build_*_with_progress`, checkpoints per source/file unit/copy, chunked in cheap loops); cancel writes nothing (build is in-memory, export starts from the landing) and preserves plan/picks/selection/form, stale landings (selection/picks/strategy/form/output moved) are discarded whole, both installed and folder-source modes plus pak merge. Export-phase and legacy Merge Paks progress/cancel landed 2026-12-31: export checkpoints between phases (items/icons/localization/packing/pruning) with the same progress row + Cancel on merge-folder and installed exports (cancel is a named partial export — written paks recorded, rollback backup named, never silent), legacy Merge Paks analyze per-source and merge per-source with cancel leaving no destination pak (write happens last). Remaining: 🖥️ eyeball | M | 🖥️ Progress/cancel eyeballed on a real 100+-mod merge (logic tested) |

## Tier 4 — Distribution and UX

| Item | Effort | Gate / done means |
|---|---|---|
| Screenshots/GIF in README | S | 🖥️ Needs a real desktop session. Headless tried 2026-12-31, not feasible in sandbox: Xvfb lacks libxkbcommon-x11 (GUI panics at startup), no Wayland compositor installed, egui_kittest snapshot needs wgpu deps not in tree. `scripts/capture-screenshots.py` instead: synthetic game/config in temp (no real data), launches the real binary, walks pages, captures via ffmpeg/grim/screencapture to `docs/screenshots/` |
| Code signing / notarisation (SignPath.io free-for-OSS Windows, Apple Developer ID macOS; first-start instructions stay on release page until then) | M | External accounts/approval; CI wiring after |
| Accessibility pass: landed 2026-12-30 (GUIDE) — F1 shortcuts list, focus ring (active fill + 2px accent stroke; TEXT-on-accent 1.5:1 fixed), muted text brightened 3.3→7.4:1 with every text/fill pair pinned ≥4.5:1 by test (one dark theme only, no light theme to measure), icon-only buttons named via hover+accesskit, embedded symbol/CJK subsets + system CJK fallback pinned by test. Remaining: 🖥️ visual check + screen-reader pass on a real desktop; a light theme would need its own measured pairs | M | 🖥️ Visual check |

## Tier 5 — Performance (profiling-gated)

None of these start on vibes. Each needs 📊 a measurement showing
the current path hurts, then a before/after number.

- Persistent on-disk vanilla index keyed by game version / pak
  mtimes. Parallel filtered loading fixed minute-long startup; a
  cache adds invalidation complexity. Measured 2026-12-31, not
  landed: metadata/index scan of 200 mods (50-entry pak each)
  70 ms incl. process start (`--list-mods`), full parse scan of
  40 paks / 2,000 entries / 400k items 0.46 s (`--scan-paks`) —
  rebuilding the index is not the startup cost; revisit only
  with a full-game profile showing otherwise.
- Scan/audit: borrowed count/shape helpers instead of deep-cloning
  trees, parallel per-pak. Single-threaded today; full-game audit
  completes in seconds-to-minutes.
- Shared parallel helper shipped 2026-12-21:
  `util::parallel_slots` (work-stealing, slot-ordered results,
  explicit panic policy per site) now backs pak collect, file
  indexing, item loading and tex batch conversion. Remaining
  hand-rolled pools are stateful/chunked by design (per-worker
  zip handle in pak entry reads, relation-index chunk merge).
  Clone/allocation audit via benches + flamegraph on full-game
  load, fix top offenders only.
- Parallel entry compression on export: landed 2026-12-31.
  Entries ≥8 and 8-512 MiB total compress per-entry on the
  worker pool (largest first) into in-memory zips, raw-copied
  in write order; byte-identical output pinned by test.
  Measured synthetic 200-entry / 39.6 MiB table-XML pak
  (re-pack): 11.71 s → 8.96 s dev profile (-23%) on the
  1.5-shared-CPU sandbox, identical md5. Deflate stays
  level 9: measured 23 MB synthetic table XML, level 6 ~2×
  faster (213 vs 442 ms) but +5.8% size; mod exports are
  small, size wins.
- Concrete hot spots found by audit (2026-12-17; line refs dropped
  2026-12-19 as they churn — grep the symbol), each 📊 before/after.
  Remaining: pak unpack/merge-execute all-RAM by signature
  (`pak.rs`; plan/pack/write stream since 2026-12-30 —
  unpack keeps the strict all-or-nothing verdict, merge
  execute holds the merged set it is about to write).
  Fixed 2026-12-30: scan classification counts from the
  borrowed DOM/JSON value and item identities alone, no
  typed deep-clone just to count. Fixed 2026-12-21:
  scan/audit `read_entries_each` is two-phase (central-directory
  names first, local-header seek only for kept entries;
  synthetic 20k-binary pak 118.6 → 58.9 ms); icon DDS decode
  was already behind the GUI texture cache (hits and misses),
  not per frame.
  Fixed since the audit: lang filtered rows are `Arc` (no per-frame
  index clone), mod-form dirty check is fieldwise without rebuilding
  the form, `has_unsaved` runs only on close request; and
  2026-12-21: conflict scan FxHash + in-place prefix keys, archive
  Guard ASCII fast path, Lua missing-refs Cow lowercase lookups,
  config dump hashed once per import, material sub-names borrowed
  (no per-frame Vec<String>), entities filter cached like scripts,
  completions computed once per frame (and `defined_identifiers`
  dedup no longer O(n²)). Later 2026-12-21 (synthetic benches, dev
  profile): cfg parse/merge/sync O(n) and analysis without
  triple-lowercase (10k keys/20k lines: parse 1.56 s → 10 ms,
  analysis 18 ms → 2.6 ms); `novel_shapes()` dedups by
  template+names before formatting and large known-shape/registry
  tables binary-search (prefab 3.37 ms → 0.68 ms, material
  1.19 ms → 0.40 ms per call; a wide borrowed hash/tree key
  measured ~70× slower and was rejected); catalog tag→attr spec
  index + indexed `field_info` (`validate_item` 19 µs → 7.6 µs);
  icon lookup via lazily built first-match index (8k icons:
  ~407 µs → ~26 ns per stem lookup); merge page plan/conflict/
  overlap/pak offsets cached instead of rescanned per frame, mod
  rows borrowed; material/.adb entry novel-shapes + saved-text
  baseline lazy on first detail view instead of serializing and
  shape-scanning every entry at load. Final 2026-12-21 batch
  (dev profile): export loose-file dedup was pairwise
  `same_path` — O(n²) with two `canonicalize` syscalls per
  pair (2,000 loose files: `--export-plan` 45.3 s → 43 ms,
  plan output identical); merge duplicate-id pass rescanned +
  retained over all merged items per group and cloned
  class+id keys per row (2×15k rows, 3k duplicate ids:
  plan ×5 7.73 s → 220 ms; bench in `examples/perf.rs`).
  Each remaining item has an
  in-repo cached precedent; fix opportunistically, measure the
  big ones.
- Binary-size experiment: measured 2026-12-31, kept
  `opt-level = 3` + fat LTO. `opt-level = "s"` (same fat LTO):
  28,684,952 → 21,494,264 B (-25%; gzip -9 12.82 → 9.69 MB),
  but `--scan-paks` 40 paks/400k items 0.457 → 0.509 s
  median (+11%) and 39.6 MiB re-pack 1.76 → 1.82 s (+3%);
  `--list-mods` unchanged (70 ms). ~3 MB download saving is
  not worth double-digit parse cost at base-game scale.
  Keep `panic = "unwind"` (`catch_unwind` job isolation).

## Tier 6 — Code health

### Bug debt found 2026-12-17 (hunt; fix before refactors above)

| Item | Effort | Notes |
|---|---|---|
| Simplification, big: page list/detail scaffold; CLI/GUI shared conflict/export logic | M–L | Landed since measured 2026-12-17: PageSource + `Custom(PathBuf)` source resolution, `EntryState<T>` twin-state unification, Browser kind collectors in core, shared kind toolbar + list-column scaffold (2026-12-20); Browser detail allocs trimmed same day (single-buffer `XmlNode::summary`, reused XML-tree path buffer, `location_eq` pending checks). Browser rework Phases 0–7 landed 2026-12-21 (plan folded into GUIDE + this row, plan file deleted): characterization tests, scaffold extraction, `KindState`/`LoadState`/`SelectionId` unification (no state swapping, one stored `PageSource` — `item_source()`/`lang_source()` remain derived mod-index accessors for pool APIs, not a second stored source type), Specific/Generic eliminated into typed + collapsible raw sections with Files typed previews, row-kind raw anchor (containing XML at the highlighted row, typed refresh/error after raw edits), navigation funnel `goto(kind, identity, source, load_policy)` (relations/Open in editor/Show in Files/history; legacy per-kind Page variants deleted, Page::Storm editor kept), Phase 6 keyboard (Ctrl+F/↑/↓/Enter, Audio Space guard) + one count/status/empty/loading wording shape on all kinds, Phase 7 deletion audit clean (no `BrowserView`/toggle/`generic` plumbing/state swapping/`pending_jump`/`kind_header`/second source types; localization 274/274, no dead keys). Honest LOC for the whole rework from `395e556`: +7,549/−2,712 lines overall (net +4,837; crates +7,057/−2,302) — it grew: raw sections in every kind, the row anchor, the funnel, keyboard and ~1,000 lines of characterization/regression tests are new functionality, not moved lines; the deleted mode/swap machinery is inside that net. Deferred with why-not-now: detail-local tabs for ADB/Materials (collapsed raw section solves the length; revisit only if eyeball says cramped — never a page-level mode), stored `LoadState::Failed` (failure toasts with skipped counts and returns to the Load button, previous loaded state kept; a variant would be decoration until failure must persist), full typed editing inside Files (preview + Open in editor keeps one dirty owner per kind), Scripts Entities as a tenth kind (tab inside Scripts, same scaffold), raw section default expanded (collapsed, remembered per kind). CLI/GUI shared conflict/export logic; per-kind detail bodies deliberately not forced into one abstraction |

| Item | Effort | Notes |
|---|---|---|
| Perfect round-trip for everything parseable: Lua, `.ent`, `.mtl`, `.adb`, Prefab, `.cdf`, blend spaces, command lists, animation JSON, Skald, GameXml registry, cfg, localization XML, manifest, table XML (detail below) | L | Parse→serialize→parse identity everywhere; byte-level fidelity where feasible. Stages 1–5 done 2026-12-30 (detail below); remaining gaps are the named fallbacks (.ent structural edits, cfg edited-line normalization, multi-source table/localization staging, duplicate-key JSON, forgiving-loader-only shapes) plus full-game corpus + in-game verification |
| Full typed `.adb`/`.mtl`/texture model inside `ModData` | M | Deferred 2026-12-24 with the metadata-load rework: those kinds are inventory-loaded (counted/classified from loose files + pak central directories) and parsed on demand in Browser kinds and merge collision handling, which covers badges, provenance and merge truthfulness without holding every mod's animation/material/texture payloads in memory after a scan. Revisit if a feature needs cross-mod typed queries over them (e.g. bundle select by material/adb reference). Update same day: full load now holds every unrepresented pak entry as carried bytes (delete-folder-then-export/merge guarantee, size-guarded), so payloads are in RAM after a deliberate full load — typed models remain the deferral, bytes do not |
| Hold loose files in memory on full load; Browser kinds from memory after folder deletion | M | Landed 2026-12-31 (GUIDE Mods): distinct `held_loose` field (loose-vs-pak precedence cannot silently change), same 100 MiB/1 GiB guards now over pak + loose bytes, export/export-as/merge loose claims fall back to held bytes only when the disk file is gone (identical claim hashes, no double-pack), Browser Files/Textures/Materials/Adb/Audio/Scripts(+Entities) collectors merge held rows disk-wins. Proven load → delete folder → export-as byte-identical (pak files included) + kinds still list/read. Remaining: 🖥️ eyeball on a real loose-heavy mod; other top-level folders beside Data/Localization/root are not held |
| Per-page state structs (`PageCtx`); split giant page functions, one page at a time behind egui_kittest smoke tests | M | First page landed 2026-12-31: Config's 20 loose `App` fields → `ConfigPageCtx` (`app.config.*`), defaults identical, behind the existing egui_kittest `pages_render_populated` smoke (renders every page incl. Config). Most other pages already have state structs (`AudioState`, `MergeState`, …); remaining loose groups (loadouts, conflicts, kcd) opportunistically when touching those pages |
| Split largest files into module directories | M | Pure moves, opportunistic rule. Done 2026-12-21: app state types → `app/state.rs`, smart .adb merge → `mod_merge/adb.rs`, CLI commands → `cli_cmds.rs`. Done 2026-12-31: Files page detail builders/raw-section types → `pages/files/detail.rs` (5,651→4,802 + 864), merge provenance report → `mod_merge/provenance.rs` (5,208→~4,900 + ~310). Largest now: files page 4,802, merge core ~4,900, merge page 4,681, `app.rs` 4,305 — split further only when touching them |
| Full typed error kinds replacing `Error::Msg(String)` catch-all | M | Only when a caller needs to match on kinds. Landed 2026-12-31 for the one kind a caller now matches: `Error::Cancelled { detail }` (export + pak-merge checkpoints, exact text preserved, `is_cancelled()`); the merge folder-export handler reports it as a warning, not an error. Rest stays `Msg` until a caller needs it |
| CI YAML dedup landed 2026-12-31 (`.github/actions/setup-rust` composite: toolchain/components/cache/apt, callers keep their cache keys; `mode` job computes plain/packaging once for build.yml — release job condition deliberately verbatim, job ids/names/triggers unchanged; coverage/fuzz-nightly use the composite too). Remaining: a Testing run must prove it on GitHub (YAML validated locally only; actionlint unavailable in sandbox) | M | Testing run green on all 6 package jobs + plain push green |
| Valid RAR seed fixture for cargo-fuzz archive corpus | S | Landed 2026-12-31: committed `fuzz/corpus/*/seed-*` for every target (generator `scripts/make-fuzz-seeds.py`, grown corpus still gitignored/CI-cached), incl. a hand-built stored RAR4 verified by our own extractor (`archive_rar_seed_installs`). Local cargo-fuzz (nightly, ASan, 30 s/target seeded) found the cargo-fuzz job's failure class: `cfg_parse` render-fixpoint break on `--` comment text behind `#`/`//` (`x=a #--#3#c`), fixed in `comment_text` with regression tests; other four targets clean (57k-1.0M runs). Remaining: first green fuzz-nightly run on GitHub proves it (workflow unchanged) |
| Audited simplification debt (2026-12-21 audit) | — | All five landed 2026-12-21: ADB-merge grouping generic (`group_by_key` + `extra_attr_sets`), `util::slash_path`/`rel_slash` one home, exported-paks record deduped, load-all-kinds + startup-load share one `KindCollect` job, merge-page flattened virtualization shared (`flattened_rows`/`cumulative_offsets` in widgets, three lists migrated). Each behavior-preserving with existing tests as net; forced abstractions over differing dirty-state ownership still avoided |
| Drop the direct `tiff` 0.9 dependency in favour of `image`'s bundled `tiff` feature (already enabled for the texture importer) | S | Measured 2026-12-31 on synthetic exports for every colour type written (Gray8, RGBA8, RGBA32Float; 1×1, 4×3, 64×64, 255×17): `image`'s encoder is **not** byte/tag-identical — +12 bytes in every case, an extra Predictor tag (317) in the IFD shifting all strips. Kept the direct dependency (documented at `encode_tiff`); revisit only if upstream can suppress that tag, then re-run the same byte comparison |
| Delete `formats.rs` per-format `serialize()` methods (~110 lines) in favour of the generic XML serializer | S | Re-examined 2026-12-31 with trivia landed, kept with updated reason: the methods are no longer the serializer — trivia render is — but they own the canonical fallback forgiving-loader shapes, rootless command fragments and AnimJson still need, and they are the named parse→serialize→parse contract (now one consolidated identity test over all seven formats incl. fallback arms). Shared dispatch + sectioned trivia render factored into helpers instead; deleting the methods would trade that contract for ~110 lines and push fallback knowledge to every caller |
| Compression-analysis deferrals (external review, triaged 2026-12-21 — do not re-litigate without new evidence) | — | Rejected/deferred: declarative macro/table for adb/material parse+render+`novel_shapes` and one registry `novel_shapes` (round-trip contract at stake; trivia-tree stage 2 replaces these renderers, macro now is throwaway silent-loss risk — revisit on the trivia tree); removing `#[must_use]` via allowing `must_use_candidate` (lint deliberately added 2026-12-13, attributes catch discarded pure results under `unused_must_use = deny` — LOC cosmetics losing signal); sweep replacing qualified `crate::util::`/`crate::xml::`/`crate::pak::` paths with imports (huge churn, speculative savings, qualified paths show origin — opportunistic in touched files only); `game_xml_registry.rs` to `include_str!`/build.rs data (loses compile-time checking and const sorted-table/binary-search shape, adds startup parse/build complexity; rows already one-per-line diffable); sharing bench/example helper lines between `benches/hot_paths.rs` and `examples/perf.rs` (separate targets, common-module hack for ~34 lines). Collected-file family: shared `Origin` embedding measured 2026-12-21 at core −4 lines / +8 with call-site churn — aborted, not worth Deref magic; the one real twin (`collect_*_from_pak` adb/material) unified as `pak::collect_parsed_from_pak` instead. GUI load/clone/save family unification remains a roadmapped slice only (unverifiable GUI churn, do opportunistically per page) |

### Optimize-batch overflow (2026-12-26)

Found by the 2026-12-26 parse optimize batch, deliberately not
done there: each is its own batch with its own measurement or
risk review, not a rider on an alloc-trimming change.

| Item | Why not now |
|---|---|
| `Origin` enum + `Collected<T>` unification (~335 refs across core/parse/GUI) | Pilot measured 2026-12-31 on the material/.adb twin family, not landed: the two collected sections are 100 + 97 lines (struct + `Collected` impl + collectors each); a generic `Collected<T>` + `Origin::{Loose,Pak}` + shared collector lands at ~110 lines for the pair, saving ~85 lines, but churns ~105 field accesses in GUI/entry-page/tests (`.file`/`.db` → `.doc`, `.loose`/`.pak` → `.origin`) and renames the `Collected` trait every family shares. Net LOC win is real but small against that churn and the audio/scripts families do not fit the twin shape (extra `localization` flag, no parsed doc/lossy); do it only when touching those pages anyway, twin family first |
| `formats.rs` sectioned-XML dedupe (Prefab/blend/commands/GameXml share one sectioned shape) | Landed 2026-12-31 for the serialize half: sectioned trivia render + serialize dispatch shared, identity proven per format first (consolidated test). Parse/`novel_shapes` per format stay separate — their shapes genuinely differ |
| tex mip-0-only load (skip decoding/holding unused mips) | Rejected 2026-12-30: assemble already writes into the final buffer, and the preview decodes every mip for the mip selector, so mip-0-only no longer matches the caller; the remaining intermediate chunk copy measured ~0.7 ms per 16 MiB split set (`perf_overflow` example), not worth the truncated-set forgiveness risk |
| `FileKind` enum replacing stringly file-kind tags | Landed 2026-12-31: inventory found the 13 detail-pane/type-filter labels (`XML`…`Binary`) were the only file-kind spellings crossing boundaries — no kind string is persisted (autoload toggles are per-kind bools, type-filter text is session-only), neighbouring classifications were already enums. `files::FileKind` (1 byte/row, was a fat pointer) with `label`/`from_label` as the stable spelling pair; type filter keeps matching every historical label and extension spelling, incl. extensions that spell a label (`a.audio`) |
| `DecodedImage` pixels enum (typed pixel formats instead of a byte buffer + format tag) | Landed 2026-12-31: `Pixels::{Dynamic, FloatRgba}` replaces the `img`/`floats` option pair (both/neither unrepresentable); float normals still never materialize RGBA8, every other shape materializes once. Same conversions, so DDS/TIFF bytes unchanged; per-variant conversion pinned in `tex/convert/tests.rs` |
| `CommentOverride` enum for cfg comment-marker handling | Churn/risk: cfg byte-exact save depends on the current marker rewriting; enum is cosmetic until a third override mode exists — revisit if one appears; re-affirmed 2026-12-30 |
| merge effective-choices map clone (bundle defaults + explicit picks cloned into one map per run) | Rejected 2026-12-30 with numbers: cloning 10k conflict choices measured 62 ms per 100 clones (~0.6 ms per 10k-conflict merge run, `perf_overflow` example) — negligible against merge planning; avoiding it needs a two-map lookup threaded through every merge phase around bundle-override semantics. Revisit only with a merge profile showing it |

### Architecture survey (2027-01-02, playbooks rework)

Surveyed hot spots by churn+size (files.rs, mod_merge.rs, merge.rs,
app.rs; 160k Rust lines). Safe subset landed same day (dedupe
identity_attr/trivia/pak_files_in/texture_set_key, dead wrappers
deleted, alloc-free sorts, GUI per-frame clone_set/XSD/texture-row
caches, build_merge/refresh_xml_detail/upload_texture one home;
net -76 lines, behavior identical, 816 tests). Proposals awaiting
nukuhack's pick, not started:

| Candidate | Cost / benefit |
|---|---|
| Shared staging numbering plan vs export (`export_sources` vs `write_mod_items`, comments say "mirroring") | Medium risk, high value: drift = plan disagreeing with export, silent-loss-adjacent. Strongest candidate |
| Typed merge collapse keys (`HashSet<ConflictKey>` vs `format!("{:?}")` strings per row/frame) | ~60 lines, session-only state, kills Debug-format coupling |
| `match_current` quadratic tail (xml trivia, bulk edit of 10k-row table O(mid²)) | Contained fn + characterization tests; index by (tag,key) |
| `check_schemas` re-read/reparse (O(xml × pak entries) when .xsd ships) | Medium diff, identical findings, group by pak |
| Cache Skald graph/delta summary in FileDetail | Needs edit-generation counter; stale-preview risk |
| Pure-move splits: files.rs texture cluster, merge.rs clusters, pages/mod.rs state structs | Navigation only, large churn; opportunistic |
| MergeLanding context struct (3 JobMsg variants, removes too_many_arguments allows) | Medium, cross-file |
| FileDetail::new constructor (11 literals) + editor constructors | Small, rider on next touch |

Rejected with reasons: App god-struct deepening (seams already deep,
borrow fights, unverifiable GUI), ConflictKey typed variants (opaque
keys, 70 sites churn), long-function splits as batch (locality only),
bool-cluster enums (independent flags), wholesale t()->tr(),
hash_entry by_name fast path (changes duplicate-name semantics),
test-only pub demotion (churn vs deliberate API), shallow-module
deletion (none found; facades concentrate, deletion test fails).

A note on total size, so nobody re-litigates it: 75,370 lines of
Rust at `a383c78` (92 files; core 42,530, GUI 27,428, standalone
test files 5,412, plus inline tests counted inside core/GUI).
Under 20k is not reachable by simplification — that would mean
deleting roughly three quarters of the program: the parsers for
every KCD2 format, the ten Browser kinds, merge/export/validate,
and the test suite that keeps round-trip honest. The audited
debt above is worth a few hundred lines total. Shrink logic
where it is duplicated; do not chase a LOC target by removing
functionality.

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

Current state (stage 1 landed 2026-12-20; stage 2 foundation +
generic XML editor migrated 2026-12-30; stage 3 done
2026-12-30, `.mtl`/`.adb`/Prefab/`.cdf`/blend/commands): the shared
trivia-preserving XML tree (`xml::trivia` in the parse crate)
owns every byte — ordered element/text/CDATA/comment/PI/doctype/
declaration nodes, attribute order/quoting/spacing, whitespace,
BOM/CRLF, UTF-16LE/BE and declaration-encoding spelling, entity
spelling, self-closing vs paired — so unedited render is
byte-identical by construction and edits normalize only the
touched node; comment attachment rules are documented on the
module (plain remove/move leave comments, `*_attached` carry
them, projection sync keeps a deleted element's comments in
place). The generic XML raw editor is the first consumer: form
and text edits patch into the original bytes, its lossy warnings
are gone for documents the tree accepts, and forgiving-loader-only
shapes (invalid `--` in comments, `]]>` in text, `<` in attribute
values, conditional-like markup) fall back to the canonical
serializer with the stage-1 warnings. `.mtl`/`.adb` are on the tree
(stage 3): the typed model carries a `TypedTrivia` backing
when its projection accounts for every element/attribute
(diff sync preserves what the model cannot see — dropped
text, extras reordered after typed children), edited saves
patch into the original bytes and verify by reparse, and
forgiving-loader-only shapes fall back canonically with the
stage-1 warnings. Smart `.adb` merge inherits the vanilla
(else first source) backing, so merged output keeps that
source's comments/layout (deleted entries' comments stay in
place, moved carry, fragments inserted from non-base sources
carry their attached comments via insertion grafts — smart
`.adb` and detailed XML merge, landed 2026-12-31; provenance
names the layout and the carried-comment count). Blend spaces and command lists (incl. rootless
fragments, which keep fragment form) are on the tree too.
Table XML and STORM are on the tree (stage 4): per-source-file
exact backings (no stored baseline clone), single-file staging
patches edited rows into the source document (root/group attrs,
non-row children, comments, row order, verbatim ids/numbers),
duplicate extras split canonical into `_dup` paks, multi-source
staging canonical. Localization is on the tree too (stage 4): single-source
languages patch only edited rows into the source table
(comments/row order/unused cells survive), multi-file
merged languages regenerate canonical with warnings.
Manifest is on the tree too (stage 4): edited save patches
known fields into the original document (comments/formatting/
encoding + unknowns survive), semantic drops named.
Skald/GameXml are on the tree too (stage 4): exact backings,
trivia-first parse (model = document projection, no baseline
clone at graph scale), unknown sections in position.
No typed parser remains semantic-only. Animation JSON is on
a raw-token tree (stage 5): ordered keys, trailing commas,
number/string spelling and unknown keys survive edited
serialize; duplicate keys fall back canonical. That loss is not silent: `xml::lossy_shapes` detects it
event-based at collect/parse time, detail panes list it under
"Edited save will drop/move", and every reserializing
save/save-as/clone/extract/copy repeats it in its message;
unedited save-as/clone/extract writes raw bytes verbatim. The
generic/formats serializer also stopped dropping mixed text
entirely (it now moves before the children, like `.mtl`/`.adb`).
cfg: unedited save is byte-exact (BOM/CRLF/spacing/no trailing
newline, even non-UTF8 bytes) via an original-bytes snapshot;
edited save patches only touched lines into the original bytes
(2026-12-31: untouched spacing/markers/endings byte-preserved,
non-UTF8 byte-patches unless a touched line holds non-UTF8
bytes, then refused by line); `save_mod_config` patches settings
the same way (binds/raw/comments survive, unedited file
byte-identical, non-UTF8 mod.cfg still refused outright). Lua:
strict UTF-8 reads (loose and pak) and byte-exact unedited
save (BOM/CRLF preserved; the editor notes editing may
normalize line endings). `.ent`: unedited render/save is the
original byte-for-byte (comments/children/CRLF included);
edited render patches changed attributes into the original
document via trivia (2026-12-31), canonical + named drops
only for forgiving-loader-only shapes.
Manifest/table/localization/item-editor regeneration is covered
too (2026-12-20): an edited manifest save returns its lossy
shapes (UTF-8 declaration preserved, not flagged), and the
export preview/outcome list lossy shapes in existing
regenerated table/localization entries (carried entries and
canonical ModForge output never warn).
Manifest save patch-preserves unknown fields/elements, leaves
an unedited manifest byte-identical, and patches edited saves
into the original document via trivia (stage 4). Export carries unrepresented
pak entries forward (see GUIDE) and preserves an unedited
localisation pak byte-for-byte; edited single-source
localisation patches the source table (stage 4), multi-file
languages regenerate canonical with warnings.
Duplicate table rows and unknown children of flat rows survive
load/export (duplicates into `_dup` paks).

Per-format gaps to close:

| Format | Gap |
|---|---|
| Lua / `.ent` | Byte-exact unedited save done (stage 1); `.ent` edited renders patch changed attributes in place via trivia (landed 2026-12-31; comments/children/CRLF survive, forgiving-loader-only shapes canonical + named). Lua edited save still normalizes line endings (noted in editor) |
| `.mtl` / `.adb` | Done 2026-12-30 (stage 3, trivia backing + verified diff sync, merge inherits vanilla backing) |
| Prefab / `.cdf` / blend / commands | Done 2026-12-30 (typed models + scene fields via trivia; rootless command fragments keep fragment form) |
| Animation JSON | Done 2026-12-30 (stage 5, raw-token tree: ordered keys, trailing commas, number/string spelling, unknown keys; duplicate keys canonical) |
| Skald / GameXml registry | Done 2026-12-30 (stage 4, exact backings, trivia-first parse without baseline clone; forgiving-loader-only shapes canonical) |
| cfg | Done 2026-12-31: byte-exact unedited save (BOM/non-UTF8 bytes) and edited saves patch only touched lines (spacing/markers/endings elsewhere byte-preserved; non-UTF8 byte-patch or named refusal) |
| Localization XML | Done 2026-12-30 (stage 4, single-source languages patch only edited rows; multi-file merged keys regenerate canonical + warnings; unedited pak byte-preserved) |
| Manifest | Done 2026-12-30 (stage 4, edited save patches the original document; duplicate known fields / dropped version attrs / non-bool modifies_level named; forgiving-loader-only shapes canonical + warnings) |
| Table XML / STORM | Done 2026-12-30 (stage 4, single-file staging patches the source document; duplicate extras split canonical into `_dup`, multi-source/merge staging canonical + warnings) |

How: one ordered, trivia-preserving XML tree (children, text,
comments, PIs as nodes; attribute order kept) under all XML
formats instead of per-format `clean_node`/renderers (see
fixtures per format). Typed models project from that tree and
write edits back into it rather than serializing from scratch.
JSON/cfg get the same treatment at smaller scale (ordered keys,
raw tokens).

Verification: `crates/modforge-core/tests/corpus_round_trip.rs`
(synthetic corpus always in CI, incl. stage-3/4/5 typed
trivia byte-identity vs named fallback per format; real
corpus ignored, run with
`MODFORGE_CORPUS_DIR=<archives> cargo test -p modforge-core
--test corpus_round_trip -- --ignored --nocapture`, nested
paks recursed). First real run 2026-12-20 over the uploaded
archives (18 archives, 7,848 entries incl. 272 nested paks):
6,690 checked entries (5,318 XML, 696 `.mtl`, 305 Lua, 144
`.ent`, 104 `.adb`, 60 manifest, 52 other XML-like, 11 cfg),
**0 semantic parse→serialize→parse failures** (generic and
typed `.mtl`/`.adb`; unedited `.ent` render byte-exact on all
144), 65 unparseable XML counted separately, byte diffs on
nearly every reserialized XML (canonical layout), lossy shapes
dominated by CRLF (5,997 entries), declaration encoding
(3,107) and BOM (2,999), with comments in 265 and mixed text
in 6. Stage-4/5 real rerun 2026-12-31 over the uploaded
archives in the sandbox: 6,510 XML checked (6,387
byte-identical generic serialize, 123 unparseable, **0
semantic failures**); typed trivia byte-identical /
named fallback per format — table 2,169/0, Skald
3,268/0, localization 423/0, GameXml 371/0, STORM 25/1,
manifest 60/69 (fallback = missing known fields
materialized by patching, not a trivia refusal),
animation JSON 3/0, plus stage-3 formats all carried
(.mtl 696, .adb 125, commands 110, blend 33, prefab 20,
.cdf 2). The rerun also caught and fixed literal
CRLF-in-text projection normalization and duplicate
localization rows being rewritten unedited.
Full-game-install corpus still to run when available:
every parseable file must satisfy bar 1, bar 2 diffs counted
per format until zero (or explicitly waived per shape). Fuzz
round-trip (existing seeded parser fuzz) extended to
serialize→parse identity. Until a format is perfect, its
editor detects lossy shapes on load and warns before save
(stage 1, done for raw XML/Materials/ADB/`.ent`/cfg/manifest/export), and
unedited clone/extract copies original bytes, never a
re-serialization.

Staged order: (1) lossy-shape detection + editor warnings and
byte-exact Lua/`.ent`/cfg saves — **done 2026-12-20** (corpus
harness included; manifest/table/localization warnings landed
same day); (2) shared trivia-preserving XML tree + renderer
unification — **tree done 2026-12-30** (corpus harness counts
trivia byte-identity vs named fallback per entry; `xml_trivia`
fuzz target + seeded truncation/flip/generated-edit tests;
generic XML raw editor migrated end-to-end as first consumer,
renderer unification for typed formats rides stages 3-4);
(3) `.mtl`/`.adb`/Prefab/`.cdf`/blend/commands on it — **done 2026-12-30**;
(4) Skald/GameXml/table/localization/manifest — **done
2026-12-30**; (5) animation JSON raw-token tree — **done
2026-12-30**; corpus diff report each stage (synthetic in
CI; real uploaded-archive corpus rerun 2026-12-31 above;
full game install still to run when available). Remaining gaps,
honestly: `.ent` forgiving-loader-only shapes canonical (named),
cfg wholesale-rewrite regions render canonically,
table multi-source/merge staging and duplicate `_dup`
splits canonical, localization multi-file languages
canonical, duplicate-key animation JSON canonical,
forgiving-loader-only XML shapes canonical + warnings
everywhere, merge canonical except `.adb`/detailed-XML layout
inheritance with comment grafts. GUI surfaces not screenshot-verified in the
sandbox; in-game validation owed.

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
> the scale is known — done for the uploaded corpus (265 entries
> with comments, 2026-12-20); (b) comments as ordered trivia
> nodes in the shared XML tree, parse + write, with corpus/fuzz
> round-trip tests for every position above — **done 2026-12-30**
> (before/after root, inside elements, conditional-like and
> invalid-`--` named errors, comment-vs-text ordering; adjacent
> to attributes is impossible in well-formed XML — a comment
> cannot sit inside a tag — so that position is the named-error
> fallback); (c) editor/merge attachment rules + lossy-shape
> warnings until (b) lands (warnings done stage 1; editor rules
> documented on `xml::trivia` and live in the generic XML editor
> 2026-12-30; `.adb` merge attachment done stage 3 — deleted
> entries' comments kept in place, moves carry — other
> formats ride stage 4). Until
> a format migrates, a save that drops comments must say so —
> never silently.

Deliberately not planned: `.properties` config migration (churn
until a key must change incompatibly — that change is the trigger,
not before), pedantic/nursery Clippy wholesale (selective lints
only), mmap pak reading (`unsafe_code = "forbid"`).
