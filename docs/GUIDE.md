# ModForge guide

What every page does, why it exists, and a little of how it works underneath.
For the feature checklist see [FEATURES.md](FEATURES.md); for building/hacking see
[DEVELOPMENT.md](DEVELOPMENT.md).

## First: point ModForge at something

**Settings → Game directory** accepts two kinds of folder:

1. **A real KCD2 install** (contains `Data/`, `Localization/`, `Mods/`), or use
   *Detect via Steam*. This unlocks everything: base-game items, localisation,
   icons, validation against the game's own schema.
2. **A folder full of mods** — no game needed. If the folder has no `Data/` and no
   `Mods/` subfolder, but its subfolders carry `mod.manifest` files, ModForge treats
   the folder itself as the mods folder. Browsing, editing and exporting those mods
   works; base-game data (vanilla items to clone from, schema validation, game
   localisation) is simply unavailable. Handy for a mod collection on a drive, or
   for working on a machine without the 90 GB install.

*Technical:* one function decides this (`paths::mods_dir`): real install layout
wins, otherwise the manifest heuristic, otherwise `<dir>/Mods` (created on scan).
Every page goes through it, so install/export/loadouts/conflicts all agree.

## The pages, in sidebar order

### Home
Shortcuts to Mods/Items/Settings, recently opened mods, launch the game via Steam,
open the game folder. Nothing else — it is a landing pad, not a dashboard.

### Mods
The list of everything in the mods folder: search, create, import, install from
archive (button or drag & drop `.zip/.7z/.rar/.tar/.tar.gz`), delete, restore from
Trash, export. This is where a mod's life starts and ends.

*Why:* KCD2 mods are folders with a `mod.manifest` plus `.pak` files (ZIP archives
with a game-specific layout). Doing that by hand is error-prone: wrong mod id,
wrong folder name, stale files from a previous version.

*Technical:* installing extracts to a staging folder, reads the manifest, then
swaps the folder in under the manifest's `modid` — so the folder name always
matches what the game expects, and a failed install never half-overwrites a working
mod. Archives are size/entry capped and cannot write outside the target folder.
Delete moves the folder to `Trash/` in the config dir; export first copies the
previous `.pak` files to `Backups/` (newest 5 kept) so a bad export is undoable.

### Mod edit (opened from Mods)
One mod's metadata (name, id, author, version, supported game versions — with an
*Auto* button that slugifies the name into a valid id), its items and localisation
counts, export button, and **Import table diff…**.

*Why table diff:* the official Modding Tool workflow is "edit the game's tables,
ship the difference". Point it at a folder of modified tables (loose XML or paks)
and ModForge compares every row against the base game, importing only new/changed
rows into your mod. Deletions can't be expressed in a patch table, so they are not
imported.

*Technical:* rows are fingerprinted by sorted attribute name/value pairs; identity
is (table class, id). Export stages files under `Data/_stage/`, packs patch tables
as `<table>__<modid>.xml` inside origin-named paks (`Tables.pak`, `data.pak`, …),
packs loose files under `Data/` into `data.pak`, voiceover `.ogg` into the matching
`<Language>.pak` (stored uncompressed, as the game expects for audio), and bumps
the mod version automatically if the exported paks actually changed.

### Loadouts
A mod list per save file (5 slots): enable/order mods, apply, see the summed buff
parameters of the active set, get warned about mod ids the game would ignore and
about conflicts inside the loadout.

*Why:* the game reads `Mods/mod_order.txt`; load order decides whose files win.
Different saves often want different mod sets.

*Technical:* applying writes `mod_order.txt` atomically, preserving comments and
entries it doesn't manage, with a backup; an empty list means alphabetical (the
game default).

### Conflicts
Scans the Mods folder **and** Steam Workshop for files shipped by more than one
mod, groups them, and lets you whitelist known-harmless overlaps. Exportable text
report; can be limited to the active loadout.

*Why:* two mods patching the same table row is the classic "my mod does nothing"
cause. The game silently uses one of them; this page shows you which.

*Technical:* every pak entry and loose file is keyed by its mount path
(case-insensitive, like the game FS); patch tables (`<table>__<modid>.xml`) are
recognized as non-conflicting by design. Workshop titles are looked up once and
cached (can be turned off).

### Items
The heart of the app. Pick a source (base game or a mod), filter by type, search by
id or human name, inspect a row, then: edit it, add it to a mod, copy it **with its
related rows**, toggle it in Henry's starting inventory, replace its icon, edit its
localisation. For rows the game can grant directly (inventory items, perks,
buffs, STORM items), **Copy Console Command** in the detail pane and item
editor copies the in-game command that gives it to Henry
(`wh_cheat_addItem <id>`, `#player.soul:AddPerk('<id>')`,
`#player.soul:AddBuff('<id>')`) — handy for testing a modded row without
hunting for it in the world. Table edits export as XML table overrides — binary `.tbl`
writing is not supported yet (`.tbl` files are read/parsed only).

*Why bundles:* a perk is not one row — `Perk` + `PerkBuff` + `Buff` reference each
other by id. Copying one without the others (or with colliding ids) is the classic
modding footgun. The detail pane shows the connected set; copying brings the whole
bundle, optionally with fresh ids and every internal reference rewritten.
**Related** is collapsed by default (relations run both ways, so it can be
dozens of rows); referenced ids in the attribute list are clickable links
instead. Copying offers **direct** (one layer: the row plus what it directly
touches) or the **whole bundle** (transitive).

*Technical:* base-game paks (Scripts.pak included) are decompressed and
parsed in parallel across cores and paks, filtered to XML that can hold
registered table rows; the relation index is built once per data load, not
per selection. Startup loads only the configured localisation language plus
English; other languages load when opened in Lang. Rows hold a
pointer into a static registry of the 185 known table types instead of cloned
metadata, attribute names and paths are interned, and the filter/bundle results
are cached per frame (egui redraws constantly; rescanning tens of thousands of
rows per frame was the old bottleneck). The registry covers every `Tables.pak`
table that used to be roadmap "not yet covered" — skills, souls, shops, alchemy
recipes, roles, cutscenes, tutorials and the lookup/join tables between them —
with id keys from the primary keys in the game's `schema0.xsd` (composite keys
for join tables, so rows sharing one half never dedupe or overwrite each
other). Unknown table types still load as generic
rows with their child XML preserved, so nothing is invisible. Validation uses the
game's own `item.xsd` plus vanilla value ranges, GUID/name rules and duplicate
checks. UUIDs are kept verbatim — the game is more forgiving than the UUID
standard and some mods abuse that. Nested XML attributes (a ClothingMaterial
row can contain hundreds of nested `Material` nodes) get a bounded preview —
name, a few scalar fields, child/descendant counts and the first child names —
instead of inlining the whole tree; **Copy XML** copies the full tree, and the
item editor shows nested nodes as collapsible sections with large trees closed
by default.

### Item editor / STORM editor / Localisation editor
Opened from Items/Lang. Typed attribute editing: enums become dropdowns with their
declared game values, buff parameters become key/operator/value rows, fields get
friendly labels, groups and help. STORM gets a rule/task/selector/operation editor.

*Technical:* attribute values are typed on load (`Bool`, `Double`, `Enum`, `List`,
`BuffParams`, `Str`, `Uuid`, `XmlNode`) and serialize back to the game's format —
including quirks like buff operators where `*` means "add relative to base" and
`%` means "multiply current". A storm item and a table row are different variants
of one enum, so invalid combinations don't exist in memory.

### Lang (Localisation)
Browse/search every localisation key per language and source, jump to
editing. The detail pane has a collapsed **Related** section listing every
row referencing the key (including `StringName` child elements in menu and
tutorial tables); clicking one opens that item. 16 game languages, loaded
on demand.

*Technical:* keys come from the game's `<Language>_xml.pak` tables and each mod's
own; export writes both the legacy `text__<modid>.xml` and the ≥1.3
`<language>_xml__<modid>.xml` names so old and new game versions both find them.

### Archive (Pack / Unpack)
Pack a folder into a `.pak`/`.zip`, unpack one back. The escape hatch for when you
want to look inside a pak yourself.

*Technical:* paks are ZIP; writing is deflate level 9, sorted entries, timestamps
clamped to the ZIP epoch — deterministic output, same input → same bytes.

### KCD Texture Exporter / Importer
One page, two directions. **Exporter:** the game's split textures
(`x.dds` + `x.dds.1…N` mip levels + `x.dds.a` alpha) assembled into TIFF — or
PNG with the format toggle — or one complete DDS, normal-map Z reconstruction,
gloss merge/separate. **Importer:** the reverse, TIFF/PNG back into a split
DDS set, format profile picked from the file-name suffix (`_dif` BC7 sRGB,
`_ddna` BC5, `_id` bit-exact), packed normal maps unpacked, alpha/gloss split
back out to the `.a` companion, or one combined DDS instead of split parts.
Batch recursive with per-file error reporting, remembered settings. Same
engine as the `ModForge tex convert` / `ModForge tex import` CLI.

*Why:* CryEngine splits textures across files; normal image tools can't open them,
and the alpha channel lives in a separate file that has to be merged back for
editing and split out again for the game.

*Technical:* BC1/BC3/BC5/BC7/RGBA8 via `rusty_dds`; ID maps stay bit-exact;
diffuse/emissive imports are tagged sRGB by format profile. Open question only
real game files can settle: whether BC5 `_ddna` normals are UNORM or SNORM —
`ModForge tex info` on a real file answers it.

### Audio
Browse a folder, filter, play/stop `.ogg`/`.wav`. For checking voiceover
and sound files before packing them (export packs `Localization/Dialog/**.ogg`
into the right language pak automatically).

### Materials
**Load game Data** collects every `.mtl` in the game paks (or open a folder /
single pak / file). Search matches path, shader, surface type, sub-material
names and texture files. The detail pane edits material attributes, texture
`Map`/`File` and `TexMod` rows, and `PublicParams` — including sub-materials
of multi-materials. Pak entries are read-only in place: **Save as…** writes a
loose `.mtl` copy for your mod; loose files save in place (Ctrl+S). Shapes
outside the known vanilla set are flagged on the selected material.

*Technical:* typed, lossless `.mtl` parser in core (attributes verbatim and
in file order, unknown elements preserved); `--scan-paks` counts materials
including sub-materials, and `--audit-unused` reports novel `.mtl` shapes.

### Skin / Hiding Groups
Pick a `.skin` file (or folder), tick which of the 8 body hiding groups clothing
should hide, write the patched file(s). Shows the file's current setting on load.

*Why:* when a helmet covers the head, the game hides the head mesh via vertex
colors; get it wrong and hair pokes through helmets. This is a Rust port of
[Kamzik123/KCD2HidingGroupsEditor](https://github.com/Kamzik123/KCD2HidingGroupsEditor),
verified against its code.

*Technical:* CryEngine chunked format; the 8 groups are bits in vertex-color
alpha. If the file has no color chunk, one is generated (white RGB, alpha set) and
offsets fixed up — same as the original tool. Parsing is bounds-checked; the
original trusted the file.

### Merge Paks
Merge many paks into one, git-style: entries that are unique or identical merge
automatically; entries with the same path but different content are *conflicts*
you resolve by picking the winning source. Merging is blocked until every
conflict is resolved — it never silently picks one. Also the way to hand-make a
single Workshop-style `<modid>.pak`.

*Technical:* entries keyed by lowercased inner path, candidates compared by
size + FNV-1a hash; output sorted, first source's casing kept.

### Scripts (Lua)
Browse and edit a mod's Lua, or switch the selector to **Base game** to
read the vanilla scripts in `Data/Scripts.pak` (read-only; copy one into
a mod to change it). For a mod: loose files under `Data/` and scripts inside
`Data/*.pak` (loose wins), entry point marked, syntax highlighting, live sanity
checks, missing-entry-point and missing-`Script.LoadScript`-target warnings, and a
*New entry point* button that creates `Data/Scripts/Mods/<modid>.lua` from a
template. Saving a pak script creates a loose override that export packs. The
editor autocompletes as you type: API tables and their functions (`System.` lists
them with signatures), method names after `entity:`, Lua keywords and standard
library, and identifiers defined in the current file. Arrow keys select,
Tab/Enter accepts (functions get `()` with the cursor inside), Esc dismisses.
No completion inside strings or comments.

The *Entities (.ent)* tab lists entity class definitions
(`Data/Entities/<Name>.ent`, loose or in a pak) and edits their `Name`,
`Script` path and `Invisible` flag, preserving any other attributes. Names
and script paths can be made up: create the `.ent` first and the Lua second,
or connect an existing script with the optional file picker. A missing script
is a warning with a *Create script* button (entity-class template, opened in
the editor immediately), never a rejection; when the script exists, *Open
script* jumps straight to editing it. No script at all is valid too, like
vanilla's area/volume classes. Loose `.ent` files pack into `data.pak` on
export like other loose Data files.

*Why:* complex mods (e.g. mercenaries-style, 100+ Lua modules) are mostly code;
the entry-point convention and load order are invisible until something breaks.

*Technical:* deliberately no Lua interpreter — a cheap checker (unterminated
strings/comments, block balance) plus reference checks. It will not catch logic
errors, and a loop missing its `do` goes unflagged. The API table behind
autocomplete is generated from call sites in the retail game's own Lua
(`scripts/extract-lua-api.py` over `Data/Scripts.pak`, then
`scripts/gen-lua-api.py`), plus a few manually added functions vanilla never
calls. That covers what vanilla uses, not the full documented API — Warhorse's
official ScriptBind docs ship only with the Modding Tools, and a TSV derived
from them can merge through the same generator. Parameter names are inferred
hints, not documentation.

### Config (.cfg)
Edit the game's `user.cfg`/`autoexec.cfg`, any `.cfg`, or the current mod's
`mod.cfg`, with comments, blank lines, binds and order preserved. The page
searches/filters the file, virtualizes long configs, and shows English details
for the selected setting. Bundled details cover every configurable key in
`cleanup.cfg` plus modding cvars such as `wh_sys_PreferredDB`,
`sys_pakPriority` and `sys_languages`; load a `DumpCommandsVars`
`consolecommandsandvars.txt` dump to add every cvar/command and flag from your
exact game build.

Duplicate active keys are highlighted red in both the file and the catalog.
Cvar names are case-insensitive and the last assignment wins, so **Clear
duplicates** removes the earlier, shadowed lines and keeps the effective one.
**Merge duplicates…** is the careful version, git-diff style: one hunk per
duplicated key showing only the competing lines (green `+` survivor, red `−`
others), with ±2 context lines on demand for the surrounding comments. Pick
the surviving line, hand-edit the merged key/value/comment (a red line's
comment can be taken or appended with one click), choose whether it
stays on its own line or moves to the last line's position, and delete or
comment out the rest. Same-value duplicates are marked obvious and apply in
bulk; differing values need an explicit pick, and nothing changes until an
Apply button is pressed.
Commented-out settings are amber and can be enabled in place; settings parked
inside a `/* … */` block stay parked, and enabling one inserts an active copy
after the block. Empty values, unknown keys and soft value warnings are flagged
without blocking save.

**Documented values vs suggested range:** CryEngine registers cvars as typed
int/float/string values with a default, flags and help text; there is no generic
engine-enforced allowed-values list or min/max in that registration. Help text
may document discrete states (`[0/1/2]`) or an open-ended number (`[0/...]`),
and `sys_spec_*` quality groups have named states plus a custom state. ModForge
therefore labels discrete states **documented values**, common/guide/inferred
choices **suggested values**, and numeric spans **suggested range**. None of
them is presented as a hard limit: an undocumented or out-of-range value may be
accepted, ignored or clamped by game code. Examples from `cleanup.cfg` are not
defaults unless the details explicitly say so, and each catalog row keeps its
source so uncertain guide data stays visible.

*Technical:* the document is a list of typed lines (setting/bind/comment/blank),
not a map — so round-tripping a hand-edited config doesn't destroy its comments.
Writing normalizes settings to `cvar=value`, the form the game documents. The
English catalog is `assets/cfg/kcd2-cvars.en.tsv`; semantics follow CryEngine's
console/config documentation, with per-row cleanup.cfg/community-guide sources.

### Settings
Game directory (or mods-only folder, see above), author name, UI language,
auto-load game data on startup, Nexus mods folder, refresh. **Load all
icons** scans every UI texture out of the game/mod paks and keeps it in RAM
for the items list; turn it off to save memory/startup time, and only the
placeholder fallback icon (the searching bunny shown for `0`/`replaceme`
icon ids, e.g. buffs) is loaded. From a terminal,
`ModForge --settings` shows current values and keys, and
`ModForge --set KEY=VALUE` updates one setting at a time
(e.g. `--set loadAllIcons=false`, `--set language=hu`). Author names the game
reserves (Henry, Hans, …) are rejected here instead of at export time.
Settings also has the **Check for updates on startup** toggle (inert while
`MODFORGE_NO_UPDATE_CHECK` is set) and shows how much disk `Trash/` and
`Backups/` use, with empty/clear buttons.

## Things that are true everywhere

- **Pages use the window.** Main lists (Items, Localisation, Config, Scripts,
  Audio, Loadouts, STORM rules) size from the current viewport instead of
  fixed pixel caps, and Config rows/cards span the available width, so
  resizing the window actually gives the content room. Search/filter fields
  (Mods, Items, Localisation, Config, catalog, Scripts, Audio) have an ✕
  clear button when they contain text; Ctrl+F focuses the page search.

- **Nothing is written until export/apply.** Editing happens in memory; closing
  with unexported changes asks first. Export keeps rollback copies.
- **Formats are the game's, unchanged.** Mod folders, manifests, patch tables,
  `mod_order.txt`, config files — a mod made here is a normal mod, and mods made
  elsewhere load here. Data formats match the original Java version too, so old
  configs/settings carry over.
- **Deliberate non-compliance:** paks stay deflated with origin names
  (`Tables.pak`, `data.pak`) instead of the Workshop's stored single
  `<modid>.pak` — the game allows hundreds of paks per mod, and origin names make
  conflicts readable. Use Merge Paks if you need the Workshop form.
- **Safety caps:** archive entry count/size limits, path-escape protection,
  mod-id rule (`^[a-z][a-z_]{0,63}$`) enforced before the game can ignore your mod.
- **Update check** once per version, opt-out in Settings, via
  `update-check.properties`, or `MODFORGE_NO_UPDATE_CHECK=1`. Local/dev
  builds never nag. The only other network call is the cached Steam
  Workshop title lookup in the conflict checker.
