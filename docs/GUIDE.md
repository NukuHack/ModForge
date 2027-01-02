# ModForge guide

What every page does, why it exists, and a little of how it works underneath.
This is the canonical feature description; verification status is at the end.
For building/hacking see [README.md](README.md#development-and-contributing).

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

Shortcuts to Mods, Browser (Items kind) and Settings, recently opened mods, launch the game via Steam (disabled while KCD2 is already running),
open the game folder. Nothing else — it is a landing pad, not a dashboard. On Linux, if Steam is not running, ModForge starts Steam itself
(detached, in its own process group) with stdout/stderr redirected to `kcd-launch.log` in the config dir, beside `modforge.log`, waits until
Steam is ready, then asks it to run KCD2 — so Steam, Proton, Fossilize and ld.so output lands in the log (timestamped header per launch)
instead of spamming the terminal ModForge was started from, and the launch toast names the path. If Steam was already running, the game
inherits that Steam's original output destination and ModForge cannot redirect it after the fact: a forwarded launch request
(`steam -applaunch`, a rungameid URL, env vars) does not change the running client's descriptors, and the only supported redirect is a Steam
launch option, which ModForge never edits for you. The toast then does not promise the log, and the log header notes the launch was not
captured. To capture that case too, set KCD2's launch options in Steam yourself to `%command% > "/path/to/kcd-launch.log" 2>&1` (with the
real config-dir path; it truncates the log each launch, and a wrong path can stop the game starting). On Windows/macOS the launch goes
through the OS handler with its output on the log, as before.

### Mods

The list of everything in the mods folder, alphabetical by mod name
(folder name when a mod has no name, case-insensitive; `--list-mods`
uses the same order): search, create, import, install from
archive (button or drag & drop `.zip/.7z/.rar/.tar/.tar.gz`), delete, restore from
Trash, export. **Open mod folder** at the top opens the Mods root in your
file manager (disabled, with a hint, until a game directory is set in
Settings; a mods-only workspace opens itself). Each card has **Open** and
**Edit** (both open the mod in the Mod Editor, as does double-clicking the
name) and **Copy ID** buttons. This is where a mod's life starts and ends.
Top-right, a small game-version input + **Check versions** checks every
loaded mod's declared `supports` versions against it (`*`, `1.*`, `1.5*`,
`1.5.*`, exact, comparators and ranges all parse): a popup lists how many
support it, warns about mods that don't declare support, and errors on
mods whose supports version can't be parsed. The input is prefilled with
the latest KCD2 version from Steam patch-note news when web access is
enabled in Settings (the update-check toggle); offline or disabled, type
it by hand.

*Why:* KCD2 mods are folders with a `mod.manifest` plus `.pak` files (ZIP archives
with a game-specific layout). Doing that by hand is error-prone: wrong mod id,
wrong folder name, stale files from a previous version.

*Technical:* installing extracts to a staging folder, reads the manifest, then
swaps the folder in under the manifest's `modid` — so the folder name always
matches what the game expects, and a failed install never half-overwrites a working
mod. Every mod root in the archive is resolved and validated (duplicate
modids, symlink/file/case-variant destinations) and staged before any is
swapped in; a mid-swap failure rolls the already-swapped mods back and
reports what could not be restored. Installed mods are enabled in
`mod_order.txt` by the core install, with an enable failure reported as a
warning; installing the same mod twice in one batch is called out. Archives are size/entry capped and cannot write outside the target folder.
A `mod.manifest` that is unreadable, unparseable, empty, or carries a
blank/invalid `modid` no longer silently resets the mod to folder-name
defaults: the mod stays listed under its folder name (parsed fields kept
when only the id is bad) and a warning toast names the file and the failure
on scan/import (`--list-mods` prints it to stderr); save/export still refuse
to overwrite an unparseable manifest. Two folders declaring the same
`modid` keep the first and warn, naming the skipped folder. Folder name
need not equal `modid`: identity is the manifest id, resolved in sorted
folder order (the same folder scan keeps), so export/delete/open-folder
act on the manifest owner's folder even when another folder is named
exactly that id — that ambiguous setup warns on scan. Editing a loaded
mod's id likewise keeps its original folder (the folder is the identity,
the id is manifest metadata): save/export update that folder in place
instead of creating a fresh one and orphaning its paks/loose files, and
an empty config invents no `mod.cfg`, and a newly created one carries only
its settings, never the generated header (that header is written only when
an existing `mod.cfg` is cleared to nothing).
Delete moves the folder to `Trash/` in the config dir; export first copies the
previous `.pak` files to `Backups/` (newest 5 kept) so a bad export is undoable.

Loading is two-level. **Load mods** (startup scan, Load now, Refresh all)
loads metadata only per mod: manifest, `mod.cfg` config, and an all-kinds
content inventory counted from loose files and pak central directories
(table/storm/localization files, scripts, entities, `.adb`, materials,
textures — a split-DDS set counts once — icons, audio, other XML/files;
the same destination loose and packed counts once). Each card shows that
inventory, so a Lua/`.adb`-only mod is visibly non-empty. The parsed
item/localization/icon pools load on demand, in the background, when you
open the mod editor, point Browser Items/Storm/Localization at the mod
and click Load (or jump there with Open in … editor), export/export-as,
or analyze a merge including it; adding rows/text to a mod loads it
first too. Nothing that reads the pools ever sees an unloaded pool as an
empty one: export and merge full-load metadata mods themselves as a
backstop, preserving unsaved form/config edits.

A full load holds the mod's **whole content in RAM**: the parsed
pools plus every pak entry no pool represents (textures incl. split-DDS
parts, Lua, `.adb`, `.mtl`, `.ent`, audio/`.bank`, generic XML, patch
`.tbl`, unknown binary), each with the pak it came from, **and every
loose file** under `Data/`/`Localization/` plus root files
(manifest/config excluded — the model generates those; paks are held
as entries, not as files; symlinks are not followed and warn). Held
loose bytes are a fallback only: export/export-as/merge and the
Browser kinds use the disk file whenever it exists, so loose-vs-pak
precedence and packing are exactly the disk ones, and fill from
memory only what deletion took. So after a mod is full-loaded you can
delete its folder and still export, export-as, merge it, pak-merge it
(pak and loose sources reconstruct from memory), and browse its
Files/Textures/Materials/Adb/Audio/Scripts kinds to the pre-delete
state. The metadata scan holds no content bytes, only counts and
pak/loose sizes.
Size guards: a single pak or loose file over **100 MiB** warns on load
(naming it); a mod whose paks + loose files total over **1 GiB** asks
first — popup with
exact sizes and an *I know what I'm doing* confirm (remembered for
that mod at that size this session), cancel leaves it metadata-only
and the action does not proceed. CLI spelling: `--allow-large-mod`.
Identical warning toasts show once per page visit; leaving and
returning shows them again.

**Native (ASI) mods** (button on this page) lists the other half of
KCD2 modding — native code — recognition only: ModForge never builds,
injects, hooks or executes it. The scan (on the click, never at
startup) covers the game root, `Bin/<build>/` and its `plugins/` /
`scripts/` subfolders (where an Ultimate ASI Loader proxy DLL such as
`dinput8.dll` loads every `.asi` beside it), mod roots, and
`Mods/<mod>/KCSE/Plugins/` (KCSE DLLs), pairing same-stem `.ini`
configs. Each entry says whether anything loads it from where it sits;
warnings name a missing loader, a plugin no loader covers, multiple
loaders, duplicate plugin names, enabled+disabled copies, and inert
binaries in mod folders. **Disable/Enable** renames `.asi` ⇄
`.asi.disabled` after a confirm naming the exact paths (the loader
only picks up the real extension; the renamed file is its own
backup); **Edit INI** edits the config text with comments/order
preserved, backing the original up to `<name>.ini.modforge.bak`.
Native mods hook game internals: expect breakage after game patches,
and suspect them first on crashes (disable all, retest, re-enable one
by one). Headless: `--native-mods [--json]`,
`--native-disable/--native-enable <path> [--apply]`,
`--native-ini-set <ini> <section> <key> <value> [--apply]`, and
`--native-install <archive.zip> [--apply]` — the last plans exact
destinations only when the archive layout is unambiguous (root
`.asi`/INI/loader files to the unique `Bin/<build>/` holding
`WHGame.dll`, `Bin/…` or `Mods/<mod>/KCSE/Plugins/…` trees, one
wrapper folder stripped) and refuses whole, naming every problem
entry, otherwise; it never overwrites an existing file.
`--native-package <folder> <output.zip> [--kcse-mod <mod>] [--apply]`
packages a native mod folder for distribution: game-relative
`Bin/<build>/…` / `Mods/<mod>/KCSE/Plugins/…` trees keep their
paths, flat `.asi`+loader+`.ini` (plus `plugins/`/`scripts/`) stay
at the archive root, flat non-loader DLLs need `--kcse-mod` to name
their `Mods/<mod>/KCSE/Plugins/` home (ambiguous otherwise), and
README/LICENSE/CHANGELOG docs ride along. Anything else — `.exe`,
data files, disabled binaries, symlinks, unknown trees — refuses
the whole plan, named. The dry-run lists the exact archive contents
(name, kind, size) plus the generated `modforge-native-package.json`
layout manifest; `--apply` writes exactly that zip (read-back
verified, never overwrites an existing output, nothing executed),
and `--native-install` accepts the result (manifest/docs skipped,
never installed). Layout
references: [tkhquang/KCD2Tools](https://github.com/tkhquang/KCD2Tools)
and [DetourModKit](https://github.com/tkhquang/DetourModKit) (MIT;
read for layout semantics, no code copied). A native binary shipped
inside a data mod or pak is a `--validate` warning (`native-binary`):
nothing loads it from there.

**HotPak feeding (dev only, opt-in)** — Settings toggle, off by
default. [KCD2Tools HotPak](https://github.com/tkhquang/KCD2Tools/tree/main/HotPak)
is an upstream dev tool, still in development ("Do not use it in
normal play"): it watches the paks in `Paks=` in `KCD2_HotPak.ini`
beside `KCD2_HotPak.asi`, and mounts a rebuilt pak over the installed
one in the running game. ModForge never mounts anything; it only
feeds it. **Detect HotPak** (explicit click, never at startup) scans
the game root, `Bin/<build>/` and `plugins/`/`scripts/` for the ASI
(`.asi.disabled` counts as installed-but-off), shows the current raw
`Paks=` value and the tail of `KCD2_HotPak.log` beside it verbatim
(the reload status, in upstream's words), and links out to the
project. Enter an exported pak path (Copy path copies it for manual
INI edits) and **Point Paks= at this pak** rewrites the whole `Paks=`
value to that one pak after a confirm naming the old value, backing
the INI up to `.modforge.bak`; saving the INI is what applies it in
the running game. Whole-value replace is deliberate: the upstream
README does not document the `Paks=` list separator, so ModForge
never appends with a guessed one — other watched paks are named in
the confirm and survive in the backup. Headless: `--hotpak [--json]`
and `--hotpak-point <exported.pak> [--apply]` (dry-run default).

### Mod edit (opened from Mods)

One mod's metadata (name, id, author, version, supported game versions — with an
*Auto* button that slugifies the name into a valid id), its items and localisation
counts, export button, and **Import table diff…**.

The metadata form has a **Form | Text** toggle at the top, like the other
typed editors. Text mode edits the whole `mod.manifest` as XML — including
elements/attributes the form has no fields for, which are carried in the
model and survive switching back to the form, a form save and export
(adding, changing or deleting an unknown element in text is a real edit,
dirty like a field change; switching modes alone never dirties). Live
validation: parse errors show inline with line/column and block switching
back, Save (button or Ctrl+S) and Export/Export as until fixed, with the
text kept intact; the root must stay `<kcd_mod>`, and shapes the model
drops/moves (comments, duplicate known-field elements, …) warn instead of
vanishing. Name/version/id/supported-version validation is the form's, in
both modes. An unedited manifest still saves byte-identical; a manifest
that does not parse on disk still refuses save/export (repair it via the
Files kind raw section, then refresh).

*Why table diff:* the official Modding Tool workflow is "edit the game's tables,
ship the difference". Point it at a folder of modified tables (loose XML or paks)
and ModForge compares every row against the base game, importing only new/changed
rows into your mod. Deletions can't be expressed in a patch table, so they are not
imported.

*Technical:* rows are fingerprinted by sorted attribute name/value pairs; identity
is (table class, id). Export stages files under `Data/_stage/`, packs patch tables
as `<table>__<modid>.xml` inside origin-named vanilla paks (`Tables.pak`, …;
rows from a source mod's pak consolidate into `<modid>.pak`, duplicate-id
rows kept from several mods into `<modid>_dup<N>.pak`, zero-padded to the
largest dup number once that passes 9 — `dup02`…`dup27` — because the game
opens Data paks in lexicographic order and unpadded `dup10` would apply
before `dup2`), and packs loose
files under `Data/` into `data.pak`, removing the packed
loose copies (re-export carries the pak), voiceover `.ogg` into the matching
`<Language>.pak` (stored uncompressed, as the game expects for audio), and bumps
the mod version automatically if the exported paks actually changed. Export is
no-loss for content the model does not represent: entries in a source
or destination pak that are not regenerated table/storm XML, model icons or
generated localisation (split DDS, audio, `.mtl`/`.adb`/`.ent`/`.lua`, unknown
files, other localisation/voiceover entries) carry forward verbatim, an
unedited localisation pak is preserved byte-for-byte, and a stale pak holding
such entries is rewritten without the represented ones instead of being
pruned whole. Export phases that deliberately share a pak (staged `data`
rows/icons with loose `Data/` files, bare `Localization/Dialog/` with
`Localization/English/Dialog/` voiceovers) merge entry by entry; a
destination or inner path claimed by two sources with different content —
including staged stems that only differ by case, like `Tables.pak` beside a
mod id of `tables` — aborts the export before any pak is written, naming
both sources. Written pak stems and known inner-path segments use canonical
vanilla casing (`Tables.pak`, `Libs/Tables`, `Libs/UI/Textures/Icons`,
`Scripts/Mods`, `Localization/<Language>/Dialog`); lookups stay
case-insensitive and existing on-disk folder/file casing is kept.
Renaming a modid renames its load-by-name files with it: a
`storm__<old>.xml` whose suffix is not the current modid exports as
`storm__<modid>.xml` (only the outer file — its `contexts/<old>.xml`
source, the `<source path>` pointing at it and rule names inside stay
exactly as authored), and a carried Data pak under the
old identity (source folder name or old storm suffix) folds its
entries into `<modid>.pak` instead of surviving as a second,
old-named pak — in place, the old pak then prunes. Foreign stems
(`data.pak`, dup paks, other mods' stems in a merge) are preserved.
The mod form validates (name, version, id format, supported versions, and
duplicate id against the other loaded mods) before anything is applied:
Save writes manifest/`mod.cfg` from a candidate and only then updates the
stored mod, and Export refuses a duplicate/invalid id instead of writing
into another mod's folder. Edits made while an export runs stay marked
unexported when it completes (dirty-generation snapshot), with a warning.
A mod whose load skipped unreadable pak entries (incomplete load) exports
only after the preview's warning is confirmed — unconfirmed export refuses,
so pruning cannot delete the previously-good pak holding the skipped
entries; `--export-plan` prints the same warning. The plan and the real
export share one discovery pass (staged stems incl. duplicate-row
`_dup<N>` paks, localization, voiceover folders, loose files, starting
inventory), so the preview cannot drift from what export writes.
**Export as…** (Mod Editor) runs the same load+export pipeline into a
chosen folder instead of the installed one, leaving the installed mod
untouched — it is not a tree copy. Paks are generated from the loaded
model plus carried unrepresented entries (a Lua/profile-XML-only mod
exports its pak with those entries, from an imported source folder
too), loose `Data/` files pack into `data.pak`, and only loose
non-loadable files (readme, `mod.xml`, notes, nested paks) carry as
files, merging case-variant folders (`data/` beside `Data/`) into
canonical casing. Parsed/verified content (items,
localization, icons, manifest, config) always wins over loose files:
a loose file colliding with a generated entry moves to
`modforge-loose-backups/` in the destination. Destination collisions
are preserved (paks entry-merged, other files renamed), never silently
overwritten; the preview lists every warning before anything is written.
Supported versions accept the game's own forms: `1.*` means any
version and `1.5*` means `1.5.*`; both save and export. A wildcard
that claims every future game version (`*`, `1.*`) warns it might
cause issues on untested versions — pin it to the version the mod
was made for (e.g. `1.5.*`) unless it was tested on newer, since
the game disables mods whose `supports` does not match. The
warning never blocks saving or exporting (`--validate` reports it
as a warning too, not an error).

**`modding_eula.txt`** (new mods): the official Modding Tools'
Mod Generator copies a bundled `modding_eula.txt` into generated
mods and calls it required, but Warhorse's published
manual-install requirements list only `mod.manifest` and no
official page found states mods must ship the file — the
requirement is unproven (researched 2026-12-30). So ModForge
copies it **verbatim when found** in the game/tools install
(game root, `Tools/` beside it, a sibling `*modding*` folder
such as the Steam Modding Tools install, or the config tools
folder; bounded depth, symlinks not followed) into a new mod
on its first save, naming source and destination; when no
source exists it warns by name and saves without it. EULA text
is never fabricated, a differing existing file is never
overwritten, existing mods are never touched, and Settings
**Copy modding_eula.txt into new mods** (`copyModdingEula`)
turns it off. 🎮 Confirm against the current official tools
whether shipping it is actually required.

**Pak size splitting** (opt-in, off by default): Settings **Pak
split limit** (`pakSplitLimitMiB`, `--set pakSplitLimitMiB=64`;
`--export`/`--export-plan --pak-split-mib N` overrides per run,
`0` = off) caps exported **Data** pak size. A Data pak over the
limit exports as `<stem>-part0.pak`, `-part1`, … instead of
`<stem>.pak` (the vanilla game's own `IPL_Characters-part0.pak`
shape); entries pack deterministically (inner-name order,
greedy by size), the index zero-pads at 10+ parts so the game's
lexicographic pak order stays part order, and the manifest is
untouched (it never listed paks). Localisation paks never split
(language naming), merge/pak-merge single-Data-pak export never
splits (combining the two refuses by name), and a single entry
larger than the limit ships alone in its part with a named
warning — it cannot be split further. A part file that already
exists but was not exported by ModForge last time is never
overwritten: that pak stays unsplit, warned. Re-exporting with
splitting off prunes the recorded parts (and vice versa).
`--validate` warns `incomplete-pak-split` on a gap, mixed index
widths, or the unsplit pak shipping beside its parts. Whether
split parts load in game is 🎮 to confirm on a real install.

**Pak priority — loose overrides load last** (opt-in, off by
default): Settings **Loose overrides load last**
(`looseOverridesLast`), the merge-page toggle of the same name
(seeded from Settings, recorded in `merge-provenance.txt`), and
`--export`/`--export-plan --loose-overrides-last` pack loose
`Data/` files into `Data/zzz_<modid>_loose.pak` instead of
`Data/data.pak`, so under lexicographic pak order they apply
after the mod's other Data paks. That a `zzz_` pak actually
wins is an inference from filename order (Data paks open
lexicographically, last copy of an inner path wins — game log),
**unproven in game** within a mod, against other
mods/`mod_order.txt`, and for patch tables applying; that is
why it is off by default and existing naming is unchanged
without it. Toggling carries entries packed under the other
name into the current one and prunes the old pak (never both
racing); with no loose files, an existing `data.pak` renames to
the `zzz_` form. Interactions: single-Data-pak export (pak
merge / Steam Workshop form) refuses the combination by name —
one pak has no load order to win — pak splitting keeps the
`zzz_` prefix on every part, and `--validate` warns
`loose-overrides-pak` on such a pak, naming patch tables inside
it, split parts, and sibling Data paks. There is no explicit
pak-order list; `zzz_` naming is the whole knob. 🎮 Prove the
naming wins in game before trusting it for a real override.

### Loadouts

A mod list per save file (5 slots): enable/order mods, apply, see the summed buff
parameters of the active set, get warned about mod ids the game would ignore and
about conflicts inside the loadout. Keyboard: ↑/↓ move the highlight in the
focused list (click a row to focus its list), → adds the highlighted available
mod, ← removes the highlighted active mod, Shift+↑/↓ moves a mod within the
loadout order (in the available list it just selects), Ctrl+S saves the slots
(same as the Save button; Apply still writes `mod_order.txt`). Changing a
loadout makes it dirty until both writes are done — Save for the slots,
Apply for the game's load order — so quitting with either outstanding shows
the unsaved-changes popup naming the slot and which of Save/Apply is still
outstanding; reverting a change exactly clears it.

Apply writes exactly the loadout to `mod_order.txt` — the file is a
whitelist (unlisted = disabled), so entries outside the loadout are
removed and named in a warning, comments are kept, and the previous
file is backed up as `mod_order.txt.bak`. An empty loadout therefore
enables nothing (a comments-only file), rather than deleting the file
and falling back to alphabetical order with everything enabled. There
is no separate channel for Steam Workshop mods: one you want enabled
belongs in the loadout like any other.

The active list shows its enabled count, with **Select these for
merge** taking exactly that set (in loadout order) to the Merge page.
At 120+ enabled a soft warning appears: users report the game
crashing around 128 enabled mods (127 fine; another tool claims
~150, other factors unknown) — the evidence is weak, the threshold
is deliberately conservative, and nothing is blocked at any count;
merging some mods into one bundle or disabling a few is the way down
if the game stops starting.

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

### Browser
One sidebar entry for everything you browse and edit in place. The kind
row at the top picks what you are looking at — **Files, Items, Storm,
Localization, Textures, Audio, Materials, ADB, Scripts**. There is no
view mode: each kind has **one list** (its own rows) and **one detail
pane** for the selected row, stacked as sections. The Browser page
itself never scrolls — header and controls stay put while the list
and the detail pane scroll independently:

- the **typed section**: the kind's own editor or preview — the items
  table with bundles and related rows, the audio player, the typed
  `.mtl`/`.adb` editors, the Lua editor with autocomplete, the DDS
  preview. Storm lists storm items through the Items body with the
  type filter preset to Storm; opening one reaches the STORM editor.
  A storm row is labelled by its file path (list, detail heading and
  editor heading, sorted by path, searchable by path or id) — the
  generated `storm_<hex>` id is secondary, on the row hover and the
  detail ID line, and stays verbatim where identity matters
  (copy-id, delete confirm, copy-all-details).
  Textures is the Files body preset to `dds,dds.*,tif,tiff,png,jpg,jpeg,tga,bmp,webp` plus a decoded
  preview (below). Files is the general browser: its typed section is
  a preview (DDS image, audio player, material/ADB/XML summary) plus
  **Open in … editor** to jump to the kind's list for real typed
  editing, same source, with the file selected (that kind loads first
  if needed — the click is the deliberate trigger).
- the **Raw file** section, collapsible and collapsed by default
  (remembered per kind): the selected thing as a plain file —
  structured XML tree editor, text preview, hex dump with **Load
  next** paging, clone into mod, extract, save / save-as, copy path.
  Expanding it loads the file in the background (placeholder +
  spinner); collapsing it never touches the list, search, selection
  or source. A Lua script's raw section is hex only (the editor above
  is its text view), and Textures lists its split-DDS parts above the
  hex (clone/extract still carry the whole set). Items/Storm/
  Localization rows open their **containing XML at the row**: the
  row element (table tag + id, the STORM document, or the
  localisation `Row` for the key) is highlighted and scrolled into
  view, and the file is editable there under the same dirty rules
  as every other raw section — the row list stays exactly where it
  was meanwhile. Which file in a localisation pak holds a key is
  resolved when you expand (the file that won the load-time dedupe
  for that key); a containing file that is not on disk yet (a row
  copied into a mod but not exported) or no longer holds the row
  says so instead of showing a same-named file from another source.
  Beside that, an item row's Actions have **Open item raw** and a
  localisation entry has **Open entry raw**: a scoped editor for
  that single row/entry only — no hundreds of siblings — with its
  wrapper context shown and preserved (`<database><perk_companions>`
  …row… `</perk_companions></database>`, `<Table>` …entry…
  `</Table>`). It has the same **Form | Text** toggle as the other
  editors (Form is the typed attribute/key-value editor scoped to
  the row, header/footer shown around it; Text is the scoped XML),
  validates like the merge manual editor (full wrapper, group
  alone, or bare row; root/id checks; line/column errors block
  switch-back and save with the text intact), and **Save to
  containing file** splices exactly that row back into the
  containing file — siblings, comments and layout outside the row
  stay byte-identical, duplicate-id rows edit the occurrence you
  selected, and the typed pool/selection refresh like a whole-file
  raw save. The wrapper itself is preserved context (edit it in
  the whole-file Raw section; changing it here is a named error,
  never a silent drop). A row inside a pak is not rewritten in
  place — **Save containing file as…** / **Clone containing file
  into mod** write the edited containing file, as whole-file raw
  does. STORM and file-handler rows are whole documents already,
  so they keep only the whole-file Raw section. Opening loads the
  containing file on a worker (placeholder meanwhile); nothing
  loads by itself, and unsaved scoped edits guard quit/back/open
  like the other editors, with the exact reason named.

| Kind | List rows | Typed section |
|---|---|---|
| Files | every file in the paks | preview + Open in … editor |
| Items | table rows, bundles, related | row fields, relations |
| Storm | storm rows (Items body, Storm filter) | row fields, relations; STORM editor entry |
| Localization | localisation keys per language | key/value, related rows |
| Textures | DDS/TIF + raster list (`dds,dds.*,tif,tiff,png,jpg,jpeg,tga,bmp,webp` preset) | decoded preview + Save as PNG/TGA/TIFF, replace in place |
| Audio | `.ogg`/`.wav` tracks + `.bank` containers | player + waveform (banks listed, not playable) |
| Materials | `.mtl` files | typed material editor |
| ADB | `.adb` files | typed Mannequin editor |
| Scripts | Lua scripts / Entities (.ent) tab | Lua editor / entity form |

Unsaved typed edits and unsaved raw edits for the same file guard
each other: clone/extract disable while typed edits are unsaved
(they would copy the saved file, not the edits), neither side's
**Save** overwrites the other's unsaved work, and Ctrl+S saves the
typed editor while it is dirty, otherwise the raw XML. Saving raw
XML refreshes the typed kind (when already loaded and clean) so its
form shows the saved version; saving typed edits re-reads the raw
section. Row kinds follow the same rule: while raw edits to a
containing file are unsaved, the typed section says it still shows
the saved row — and if the raw edits remove or rename the row, it
says that instead (the raw edits are kept, never reverted to make
the typed side happy). Saving those raw edits in place re-parses
the file into the typed pool and re-selects the row (a removed row
clears the selection with a warning; a mod is marked unexported so
export regenerates its pak from the refreshed pool). **Save as…**
and **Clone into mod** write a copy of the edited file; they do not
rewrite the typed pool of the source you are browsing. A mod with
unexported edits warns that its raw section shows the file on disk
until you export. Nothing is silently stale or silently dropped.

Every kind shares the same scaffold by default: header row (title,
**Load all kinds**), one-line note, kind row, fixed-height
controls row, one always-allocated status line under it (source/count,
or Scripts warnings, truncated with the full text on hover), then the
fixed list/detail columns at the same position and height. A kind
whose load is running shows a spinner where its Load button was. A not-loaded kind (and
the Mods page) shows the same prompt everywhere: **Load …** button with
its explanatory note under it.

The status line always says where you stand, in the same shape on
every kind: loaded kinds show `source — shown / total <rows>` (shown
is after search/filter; Textures' total is its DDS subset), a kind
that was never loaded shows `<source> — not loaded`, and pointing the
selector at another source shows `loaded: <old>; selector at <new> —
Load to switch` — selecting alone still loads nothing. The list area
matches: a Load button with its note while not loaded, a spinner in
its place while loading, `No <rows> in this source.` when the loaded
source is genuinely empty, and `No <rows> match the current
search/filter.` when filtering hid everything. A failed load reports
the error (toast, with skipped unreadable sources counted) and
returns to the Load button — retry is the same deliberate click, and
whatever was loaded before stays loaded.

Keyboard, same on every kind: **Ctrl+F** focuses the kind's search,
**↑/↓** move the selection in the filtered list (clamped at the ends,
scrolling only when the row leaves the visible range; arrow steps are
not history steps), and **Enter** opens/activates the selected row —
Open in … editor (Files), the item/STORM editor (Items/Storm), Edit
localization (Localization), play/pause (Audio, like Space), toggle
the Raw file section (Textures/Materials/ADB), open the script
(Scripts) or its Lua (Entities). Arrows/Enter only act when focus is
nowhere or in the search field, so detail editors, combos and buttons
keep their keys; Audio **Space** keeps its stricter nothing-focused
guard, and no shortcut acts while a modal is open.

**Load all kinds** (right end of the Browser header row) loads every kind for the
current source in one background job: all selectors move to that
mod/base game and searches, type filters and selections clear, so
every editor is ready at once. In the Files kind, a parseable file's
detail has **Open in … editor**: DDS → Textures, Lua/.ent → Scripts,
`.mtl` → Materials, `.adb` → ADB, audio → Audio, table XML → Items,
storm XML → Storm, localisation XML → Localization. Every other
kind's file actions (and an item row's Actions) have the reverse
**Show in Files**: the same file, same source, in the Files kind.
Both are deliberate clicks, so they load just the target kind if it
is not loaded yet and land on the row when it arrives; row kinds
land on their list with the search preset (no row is invented from
a containing-file position).
Editing anything refreshes its previews immediately: the item
editor's live preview recomputes from the edited item every frame,
and saves/overwrites invalidate the item detail, relations,
localisation rows, icons, DDS preview, waveform and raw file
detail, so no pane keeps showing the pre-edit version.

Navigation history is unified across every page and kind: the
**◀ ▶** arrows at the top of the sidebar (mouse side buttons and
Alt+Left/Right too) walk back/forward through pages, kinds and
selected rows — the row itself is restored (by identity, with its
source), not just the kind. A row that is gone after its kind
loaded drops out of the walk; an unloaded kind lands on its Load
button with the selection pending, loading nothing. It is
in-memory only and clears when ModForge closes.

Each kind keeps its own search, type filter, selection, source and
raw-section expansion — Textures and Files, Items and Storm
included — so visiting one kind never rewrites another's filter.
Selection follows the row itself across a reload (reordered lists
keep the same file/row selected; if it is gone, the selection clears
rather than landing on a different row), and a jump to a row in
another source waits for that source to load instead of selecting a
same-named row from the currently loaded one. Each kind's loaded
data and unsaved edits stay put across switches, and dirty-discard
confirms on reload (and unload refusals in Settings) still guard
them. Nothing loads by itself — opening Browser, picking a kind or a
source loads nothing; each kind's **Load** button where its list
would be (or Settings **Load now** / a startup toggle) is the
deliberate trigger, and loads run in the background with only the
sidebar spinner showing. Every load carries a source+generation
token: a result that lands after a newer load began, or after that
kind was unloaded in Settings, is dropped instead of overwriting the
newer state or resurrecting the kind (game data, mods and language
loads are gated the same way). Clicking a row never blocks the
window either: DDS previews, raw XML parses and the item relation
index build on workers, with a blank placeholder, spinner and
"(Loading)" in the detail pane until the result swaps in (stale
results for a deselected row are dropped) — the same pattern as the
audio waveform. Reference values in item details are clickable
relations: `IconId` opens Browser Textures, `UIName`/`UIDesc`/`UIInfo`
open Localization, `Model` (`.cgf`) opens Files, sound/script/material/adb
references open their kinds, and perk/buff/item/recipe ids open the
referenced item; a known reference whose target is not in the loaded
pool is shown muted with the reason instead of as a dead click.
Material texture files, ADB animation names and script `LoadScript`
targets are clickable the same way. Relation navigation only
presets search/selection — if the target kind is not loaded, its
Load button is the next deliberate click and the row is selected
when the load lands; if the target is loaded but absent, a
"Not found" warning names it instead of silently doing nothing,
and a same-named row from another source is never selected.
Item relations search the origin mod first, then the base game. Ctrl+F focuses the active kind's
search; Ctrl+S saves the active kind (typed editor first, then raw
XML; Scripts, Materials, ADB, and Files/Textures raw XML). The KCD
Texture Exporter/Importer page stays separate — it converts files in
and out; Browser Textures browses what is in the paks.

#### Items (Browser kind)

The heart of the app. Pick a source (base game or a mod), filter by type, search by
id or human name, inspect a row, then: edit it, add it to a mod, copy it **with its
related rows**, toggle it in Henry's starting inventory, replace its icon, edit its
localisation. For rows the game can grant directly (inventory items, perks,
buffs, STORM items), **Copy Console Command** in the detail pane and item
editor copies the in-game command that gives it to Henry
(`wh_cheat_addItem <id>`, `#player.soul:AddPerk('<id>')`,
`#player.soul:AddBuff('<id>')`) — handy for testing a modded row without
hunting for it in the world. Table edits export as XML table overrides. A loose
table XML under a mod's `Data/Libs/Tables/` packs into `data.pak`; a generated
0-byte `.tbl` shadow is added beside patch tables (`<table>__<mod>.xml`) only.
Vanilla-named table XML packs XML-only: a 0-byte `.tbl` under a vanilla table
name crashes startup on game 1.5.6 (verified with `perk2perk_exclusivity` —
the loader picks the empty `.tbl` over the XML and the database load fails),
so export also leaves a loose vanilla-named 0-byte `.tbl` out of the pak.
Carried patch `.tbl` files (0-byte shadows and binary patch tables alike)
rename onto the current modid on merge and export/export-as —
`perk__big_perks.tbl` merged into `all_perks` ships as
`perk__all_perks.tbl`, content untouched, with a warning naming the
renames; under a source suffix they are inert, exactly like patch XML.
Vanilla-named `.tbl` never renames.

*Why bundles:* a perk is not one row — `Perk` + `PerkBuff` + `Buff` reference each
other by id. Copying one without the others (or with colliding ids) is the classic
modding footgun. The detail pane shows the connected set; copying brings the whole
bundle, optionally with fresh ids and every internal reference rewritten.
**Related** is collapsed by default (relations run both ways, so it can be
dozens of rows); referenced ids in the attribute list are clickable links
instead. Fresh-id cloning remaps per (class, id) — the same id in two
classes is two rows — and rewrites reference attributes only, never
unrelated text mentioning an id; a bundle hitting the 50-row cap says so
in the Related section instead of silently copying a partial set. Copying offers **direct** (one layer: the row plus what it directly
touches) or the **whole bundle** (transitive).

*Technical:* base-game paks (Scripts.pak included) are decompressed and
parsed in parallel across cores and paks, filtered to XML that can hold
registered table rows; the relation index is built once per data load, not
per selection. Startup loads only the configured localisation language plus
English; other languages load when opened in the Localization kind. Rows hold a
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
checks. Beyond `item.xsd`, a generic XSD engine
(`modforge-parse::xsd`) parses the schema subset the game ships —
elements, inline/named complexTypes, attribute type/use/fixed, and
simpleType restrictions (enumeration, numeric range, length) — and
validates table rows with named issues (missing-required-attribute,
bad-value, unknown-element as errors; unknown-attribute as a warning,
since schemas lag the game). `--validate` runs it against any `.xsd`
the mod itself ships, matching documents by their declared
`xsi:noNamespaceSchemaLocation` or table stem (`item.xsd` ↔
`item__<mod>.xml`); headless `--xsd-list` discovers schemas in the
game folder (loose `Data/` and `Data/*.pak` entries) and
`--xsd-check <schema> <file.xml>` validates one document against one
schema (exit 1 on violations). `--tbl-info <file.tbl> [--json]`
inspects one binary table structurally — format/table version,
schema hash, row count × row size, and the deduplicated string
table (exit 1 when structurally broken). Row columns are
schema-defined and not decoded: the layout is not in the file and
the shipped XSD attribute order does not always match the binary
order, so ModForge does not guess at rows or write `.tbl` files
(ROADMAP Tier 1 has the evidence). `xs:pattern` facets are named as
unverifiable rather than guessed (no regex engine in the tree, and
XSD patterns are implicitly anchored). The Files detail also has a
schema-derived editor form (2026-12-31): **Load schema form…**
(explicit click, nothing autoloads) discovers the document's schema
— declared `noNamespaceSchemaLocation` first, else file-stem match —
in the already-loaded index and the game folder on a worker, then
every schema-declared element renders as a typed form row (enum
combo, boolean checkbox, numeric/text fields, required `*` with an
Add button seeding fixed/default/first-enum, remove for optional
attributes) with live enum/range/type/length problems in the same
wording `--validate` uses. Edits touch exactly one attribute in the
same DOM the Raw Form tree | Text section serializes, so unknown
attributes (shown as preserved), unknown elements, comments and
layout survive via the trivia serializer; pattern facets show as
not verified. Rows cap at 50 with the total named. UUIDs are kept verbatim — the game is more forgiving than the UUID
standard and some mods abuse that. Nested XML attributes (a ClothingMaterial
row can contain hundreds of nested `Material` nodes) get a bounded preview —
name, a few scalar fields, child/descendant counts and the first child names —
instead of inlining the whole tree; **Copy XML** copies the full tree, and the
item editor shows nested nodes as collapsible sections with large trees closed
by default.

#### Item editor / STORM editor / Localisation editor

Opened from the Browser Items/Storm/Localization kinds. Typed attribute editing: enums become dropdowns with their
declared game values, buff parameters become key/operator/value rows, fields get
friendly labels, groups and help. STORM gets a rule/task/selector/operation editor.

Each of these editors has a **Form | Text** toggle at the top. Text mode edits
the same thing as XML text — the single row element for an item (deep
structures like a whole InventoryPreset are easier typed than clicked), the
whole STORM document, or the table-row XML for the localisation entries being
edited — with live validation: parse errors show inline with line/column and
block switching back, saving and adding to a mod until fixed, with the text
kept intact; shapes the model drops/moves (comments, mixed text, …) warn
instead of vanishing. The root tag and id attribute(s) must stay valid (the
id is edited in the XML in text mode; the path prefix stays a form field).
Undo/redo work across both modes, and switching modes alone never dirties.
The single-row raw editor (**Open item raw** / **Open entry raw**, above)
is the scoped sibling of these: same Form | Text contract, but the text
carries the table/group wrapper context and saving splices the one row
back into its containing file instead of upserting the typed pool for
export.

*Technical:* attribute values are typed on load (`Bool`, `Double`, `Enum`, `List`,
`BuffParams`, `Str`, `Uuid`, `XmlNode`) and serialize back to the game's format —
including quirks like buff operators where `*` means "add relative to base" and
`%` means "multiply current". A storm item and a table row are different variants
of one enum, so invalid combinations don't exist in memory.

#### Localization (Browser kind)

Browse/search every localisation key per language and source, jump to
editing. The detail pane has a collapsed **Related** section listing every
row referencing the key (including `StringName` child elements in menu and
tutorial tables); clicking one opens that item. Game languages plus
Hungarian, Slovak and Vietnamese mod localizations, loaded on demand.

*Technical:* keys come from the game's `<Language>_xml.pak` tables and each mod's
own, deduped by key on load (`text__<modid>.xml` wins over the
`<language>_xml__<modid>.xml` twin or a hand-named table); export writes
the keys once as `text__<modid>.xml`, never as duplicated twin files.
When one source table contributed every key of a language, the
generated table is that document patched in place (round-trip
stage 4): only edited rows are rewritten — comments, row order,
the unused second cell, extra cells and encoding survive, added
keys append, deleted rows leave their comments. Keys merged from
several files (or a shape the trivia tree refuses) regenerate the
canonical sorted table, with the lossy-shape warning naming what
that drops; an unedited pak is still preserved byte-for-byte.
Language identity is case-insensitive everywhere it is read — folder,
pak and file names (`localization/english_xml.pak`, `ENGLISH.PAK`,
`TEXT__<modid>.XML` are valid input and mean the canonical language,
shown capitalized in pickers/labels), loose `<Language>_xml/` source
folders merge with the pak, and case-variant duplicates merge instead
of one silently shadowing the other. Authored file names on disk are
not renamed; only what ModForge writes takes canonical casing.

#### Textures (Browser kind)
The Files body preset to `dds,dds.*,tif,tiff,png,jpg,jpeg,tga,bmp,webp`, one list row per
split-DDS set (main `.dds` + `.1…N` larger mips + `.a` alpha
companion + `.1a…`, total size and part count on the row; the same
inner path in two paks stays two rows) plus raster `.tif`/`.tiff`
textures. Each row carries a 20px thumbnail decoded on a worker
from a small mip (≤64px) of the main part alone — where the
main part's mip tail starts is derived from its payload size,
so sets whose main holds only smaller mips (or a larger one)
still thumbnail correctly, and the thumbnail shows opaque RGB
(a diffuse's gloss alpha does not blacken it). The
`.1…N` larger mips are never read for the list, off-screen rows
decode nothing, and a bounded LRU cache (128 entries / 4 MiB,
failures cached as placeholders) evicts least-recently-used
thumbnails as you scroll. The Files kind still lists parts individually for raw
access. BC6H/float DDS (cubemap env probes) preview via HDR
tonemapping. Select a set and the detail pane shows the decoded
image over a checkerboard (alpha reads as transparency): the split
set is assembled from the indexed parts (pak or loose) exactly as
the Exporter does, the note names the detected format (BC type and
sRGB from the header), dimensions, mip count, part count and total
size, odd-but-legal header shapes (NPOT, short chain, cubemap) and
set problems (missing/extra/inert parts, wrong mip sizes, alpha
dimension mismatch) — the same diagnosis `--validate` reports. An
alpha companion is reported (the colour main is previewed; an
alpha-only set previews the alpha). Raster images (`.png`/`.jpg`/
`.jpeg`/`.tga`/`.bmp`/`.webp`) are Textures-kind files too and get
the same big preview in Textures and Files detail —
fit/zoom/pan/checkerboard/channel, one level, Save-as and
compare included (Replace stays DDS/TIF-only). **Channel** isolates
RGBA/R/G/B/A (A as grey), **Mip** picks the mip level, drag pans
and scroll zooms (Fit / 100% / percent; pixel-nearest past 200%).
Fit fills the viewport at every mip level: large mips shrink to
fit, small mips scale up to fill it (snapping to an integer
scale when that still fills the viewport), in compare halves too.
**Save as PNG… / TGA… / TIFF…** converts the assembled
texture through the tex engine (gloss merged into alpha;
TIFF keeps BC5 normal float packing, PNG 16-bit, TGA 8-bit),
from pak or loose alike.
**Bulk export filtered…** (above the list) exports every
filtered set to a chosen folder as PNG/TGA/TIFF mirroring
inner paths, on a worker with progress; existing files are
skipped, failures continue per file, and the report modal
counts exported/failed/skipped with each failure/skip
named (first 100). A set whose parts the search filtered
out fails by name rather than exporting a partial texture.
Folder batch conversion in both directions stays on the
KCD Texture Exporter/Importer page.
**Compare** decodes the other source's version of the
selected texture — a mod texture against vanilla, a
base-game texture against the Clone-into-mod destination —
side by side, blink (Show other toggles), or slider (drag
the divider), with the same channel/mip/zoom controls on
both and a diff line naming the other set's
format/dimensions/mips and set-size delta. The click
collects the other source's index on a worker (cached, or
reused from the Files kind); nothing loads by itself, and
a texture absent from the other source says so.
**Replace…** imports a PNG/TGA/TIFF/JPEG over the selected
set: BC encode by format profile (destination suffix —
`_dif` BC7 sRGB, `_ddna` BC5, `_id` RGBA8, … — with a manual
**Profile** override), full mip chain, alpha/gloss split into
the `.a` companion (merged alpha channel, or a separate
`<stem>_alpha.*` file with the gloss checkbox), and output
shape **Match existing** by default (split `.1…N`/`.a` when
the current set ships mip parts, one combined `.dds`
otherwise; both forceable). Encoding runs on a worker and
nothing is written until the confirm names every file
written (new vs overwrite, with sizes), every stale part of
the old set that will be removed, and the backup folder
(`Backups/texture-replace/<stem>` in the config dir) the
originals are copied to first — a failed backup aborts
before any write, and cancelling changes nothing. Loose
mod/custom textures replace in place (a `.tif` source is
superseded by the DDS set and named as a removal);
pak entries and base-game textures are never written over —
**Replace into mod…** writes the replacement as loose files
into the Clone-into-mod destination (a mod's own pak
texture defaults to that mod), where stale loose parts at
the destination are likewise named and backed up. The
Textures list reloads after a replace into its own source;
unsaved raw edits in the list block replacing until saved
or discarded.
Clone into mod / Extract carry the whole split set as one unit
(every target is checked before the first file writes, so a blocked
member cannot leave a half-cloned set), and
the **Raw file** section below shows the split parts and the hex
dump of the raw selected part. The **Used by** section lists the
back-links: item rows whose `IconId`/`icon_id` (or other `.dds`
attribute) references this texture, and materials whose texture
files reference it (a `.tif` material source matches the shipped
`.dds`, split parts included; a same-stem texture in another
folder does not claim a path reference). Only already-loaded
kinds are searched — the pointed mod's items when full-loaded,
base-game items when game data is loaded, and whatever the
Materials kind has loaded — and the section names exactly what
was searched, qualifying its count whenever a kind in scope is
not loaded, so "0" never silently means "unused". **Load items /
materials to search** widens the scope deliberately; clicking a
referrer jumps to that item/material through the same relation
navigation as forward links (nothing loads by itself). At most
200 rows per group are shown, with the remainder counted. For
TIFF/PNG/TGA ⇄ split-DDS conversion with format profiles, gloss
split/merge and batch mode, use the KCD Texture Exporter/Importer
page.

*Technical:* assembly reuses the core split-DDS loader in memory
(`tex::kcd::assemble_parts`), classification/format/diagnosis the
typed set unit (`tex::set`), decode via `rusty_dds` (BC4 presented
as grey, SNORM remapped) on a worker. The bounded preview cache is
the one selected texture: all its mips stay in RAM so channel/mip
switches re-upload without re-decoding, failures are cached too,
and selecting another texture replaces it. Set rows collapse once
per search/type change and are cached (synthetic 64k rows / 16k
sets: ~16 ms). Sets over 512 MiB are not
previewed (clone/extract still work).

#### Audio (Browser kind)

The **Mod:** selector picks the source — base game (every `.ogg`/`.wav`
plus `.bank` containers in `Data/` **and** the voiceover oggs in
`Localization/` — a real install has ~300k of those against 225 Data oggs
and 345 banks in `Data/Sounds.pak`; indexed by name+size from central
directories, collected in parallel across paks, `Mods/` excluded) or one
mod's folder (loose files and its paks, its `Localization/` voiceover
included) — list + detail pane like Files; or open a folder / single pak /
file. Picking a source does not load it: click **Load audio** where the list
would be. Search matches inner path and source pak (so `.bank` filters to
banks); the ~300k-row list is virtualized and filtering is cached per
(search, language, scope) and parallel past 20k rows. Two pickers compose
with search: **Language** (All plus the voice languages actually present
in the load, derived from voiceover pak names / `Localization/<Language>/`
paths — a source without voiceover offers only All) filters localization
rows only, and **Show** scopes the list to All / Only localization / Only
non-localization. Non-localization rows have no language, so they follow
Show alone: English + All is English voiceover plus Data sounds, English +
Only localization is just the voiceover, English + Only non-localization
is just Data sounds. Localization rows with no derivable language show
only under Language All. A chosen language the next load lacks resets to
All; unloading resets both pickers. The status row carries a **Length**
filter: minimum/maximum seconds (0 = any, bounds inclusive) plus an
**Unknown** toggle. Nothing is probed on load or page open — setting a
bound probes durations of just the rows the other filters show, in the
background (pak entries read in bounded batches per pak, loose files by
head+tail; `.ogg` length from the container granule, `.wav` from the
RIFF header), and the status line counts progress (`probing 12,345/
300,000`) as batches land and the list narrows. Unknown length —
`.bank` containers, unparseable headers, rows not probed yet — follows
the toggle explicitly (shown by default; the status line counts how
many unknown rows are shown/hidden), never silently dropped. Widening
search/language/scope probes the newly shown rows; clearing both bounds
cancels probing and keeps probed durations for the next bound.
`min > max` matches no known lengths and says so instead of swapping.
Voiceover rows carry their `Localization/` prefix. The detail pane is a player:
play/pause (Space toggles the selected track when no field is
focused), restart, stop, elapsed/total time with hundredths
(`0:00.25 / 0:00.46`, so sub-second sounds do not read `0:00 / 0:00`)
and a waveform of peak bars (decoded in the background, played part
highlighted; bar resolution adapts to the clip length, so a short
sound fills the width with as many bars as a long track) you can
click or drag to seek to an exact position (seeking a file that is not
playing starts it there; Vorbis reports no length and cannot seek in
the decoder, so length comes from the Ogg container and seeking
recreates playback at the target page). Pak entries decode from memory,
loose files stream from disk. It also copies the
inner path, and **Clone into mod** / **Extract to…** copy the file
preserving its inner path, confirming before overwrite — voiceover clones
under the mod's `Localization/`, everything else under `Data/`. **Load
audio at startup** in Settings does the base-game (Data + Localization)
collect automatically; opening the kind loads nothing. For checking
voiceover and sound files before packing them (export packs
`Localization/Dialog/**.ogg` into the right language pak automatically).
`.ogg`/`.wav` play; `.bank` FMOD containers are listed and clone/extract
byte-exact but do not play (play button disabled, detail pane says why) —
UiSound references like `ui_inv_item_weapon_shield` are events inside those
banks, not files, which is why they resolve to the ItemUiSound table entry
instead of an audio row.

#### Materials (Browser kind)

The **Mod:** selector picks the source — base game (every `.mtl` in the game
paks, collected in parallel across paks) or one mod's folder (loose files and
its paks) — list + detail pane like Items; or open a folder /
single pak / file. Picking a source does not load it: click **Load
materials** where the list would be (same on the Files, Scripts and
Localization kinds). Search matches path, shader, surface type, sub-material
names and texture files. The detail pane has a **Form | Text** toggle at the
top: Text edits the whole `.mtl` as XML with live validation (errors inline
with line/column, blocking switch-back/save/save-as/copy until fixed; lossy
shapes warn only for the fallback shapes below). The detail pane edits material attributes, texture
`Map`/`File` and `TexMod` rows, and `PublicParams` — including sub-materials
of multi-materials. Pak entries are read-only in place: **Save as…** writes a
loose `.mtl` copy for your mod; loose files save in place (Ctrl+S).
**Load materials at startup** in Settings does the game-Data collect
automatically. Shapes
outside the known vanilla set are flagged on the selected material.

Edited saves patch only your edits into the original file
(round-trip stage 3): comments, mixed text, interleaved unknown
elements, layout, declaration encoding, BOM, CRLF and UTF-16
survive in position, deleting a texture/sub-material leaves its
comments behind, and an unedited save is byte-identical. Only
shapes the strict trivia tree refuses but the forgiving loader
tolerates (invalid `--` inside a comment, `]]>` in text, …)
fall back to a canonical reserialize, with the **Edited save
will drop/move** warning naming what drops — never silent.

*Technical:* typed `.mtl` parser in core (attributes verbatim and
in file order, unknown elements preserved; semantic round-trip); `--scan-paks` counts materials
including sub-materials, and `--audit-unused` reports novel `.mtl` shapes.

#### Files (Browser kind; the raw section every kind shares)

Browse **every** file in the paks: the **Mod:** selector picks base game
Data or one mod's folder, or open a folder / single pak. The index is pak
entry names + sizes only (nothing decompressed) plus loose files; search
filters by path, the type field by extension or kind label (`xml`, `dds`, `Lua`, `Binary table`, `Texture/Image` — the exact kind spellings the detail pane shows, case-insensitive;
comma-separated alternatives like `lua,ent` match any; `dds.*` is a
literal split-DDS-part token, not a glob/regex, and `(none)` matches
extensionless files — combinable like `(none),xml`, while clearing
the field still means allow-all). **File types**
(Files kind, once a source is loaded) opens a census popup: every
extension in the loaded index with its count, grouped by how ModForge
itself handles the format — **Parsed + specially handled** (a dedicated
editor/preview/player/page: DDS, playable audio, `.adb`, table/STORM/
localization XML, `CrCh` chunk table, movie headers, archives…),
**Parsed** (format read without a dedicated editor: generic XML, text/
JSON, `.tbl` structure), **Not parsed** (listed and
clone/extract only, hex preview; `.bank`/`.fsb` containers are
recognized, not decoded). The popup states its scope: the whole
loaded index, search/type filters ignored, counts per file — so `xml`
appears in two groups when table/localization XML and generic XML are
both present. Grouping derives from the same classification the
editor jump uses, not a hand-kept list. The detail
heading path and the metadata line under it are selectable text
(drag to select, Ctrl+C copies the whole path — long paths wrap in
the detail column), same as the other kinds' detail headings, on
Files and Textures alike.
Selecting a file shows metadata plus a typed preview (DDS image,
audio player, XML/material/ADB summary, Lua note) with
**Open in … editor** where a typed kind owns the file; the
collapsible **Raw file** section under it reads the file itself
(8 MiB text/XML preview cap; bigger text still previews truncated
from a bounded head sniff, bigger binary pages in as hex, and
clone/extract always work): text for XML/JSON/Lua/text — including
`.node` (one-line XML), `.dtd`, `.sln`, `.py`, `.widsh`, `.md`, and
any unknown extension whose head sniffs as printable text — a hex
dump for binary (`.bai` gets an honest not-decoded note with its
size) — **Load next
[N] KB** pages more binary bytes into the dump (the KB amount is
remembered; the button disappears at EOF). XML files — the generic game-XML registry roots and
any other well-formed XML — get a **Form | Text** toggle: Form is the
structured tree editor (expand elements,
edit attributes and text, add/remove attributes and elements), Text edits the
whole file as XML text with live validation (errors inline with line/column,
blocking switch-back/save/save-as/clone/extract/copy until fixed). This is
also the whole-file text view under the Items/Storm/Localization row kinds
and the Entities tab (`.ent` XML); Lua and cfg are already text editors, and
Textures/Audio are binary. Shapes
outside the known registry are flagged, never rejected. This editor
is on the trivia-preserving XML tree (round-trip stage 2): an edited
save patches only your edits into the original document — comments,
processing instructions, DOCTYPE, CDATA, mixed text, interleaved
unknown elements, layout, attribute quoting, declaration encoding,
BOM, CRLF and UTF-16 survive in position, and deleting an element
leaves its comments behind rather than dropping them. Only shapes
the strict tree refuses but the forgiving loader tolerates (invalid
`--` inside a comment, `]]>` in text, …) fall back to a canonical
reserialize; then the detail pane lists what drops/moves under
**Edited save will drop/move** and the save/clone/copy message
repeats it, never silent. An unedited Save as…/Clone/Extract writes
the raw bytes verbatim either way. The same warning shows in the Materials, ADB,
`.ent` and cfg editors. Table XML and STORM are on the trivia tree
(round-trip stage 4): when every row staging to one output file came
from a single source table file, export patches only the edited rows
into that document — root/group attributes, non-row children,
comments, row order, verbatim ids/numbers and encoding survive, an
unedited export is byte-identical, deleted rows leave their comments,
added rows append to their group. Duplicate-id extras still split
into `_dup` paks (the first occurrence patches the source document,
the split file is canonical — trivia is per file), and multi-source
staging (merge, several files consolidating into one patch table, a
file splitting across patch tables) plus forgiving-loader-only shapes
fall back to the canonical writer. STORM documents patch the same way
(`<conditions>` stays `<conditions>`). Localization patches the
same way when a single source table contributed the language.
Skald databases and GameXml-registry documents carry exact
backings too: ordered children/text and unknown sections stay
in position on an edited save, unedited is byte-identical. A Skald
`<Database>` also gets a read-only quest/dialog graph in Files
detail: entry nodes plus identified `Nodes`/`Elements`/`Dialogue`
descendants, pan (drag) / zoom (Ctrl+scroll or +/−) / search /
click-to-select with a detail panel whose identity fields
(`name`/`id`/`guid`, present attributes only) edit in place like
the typed delta. An edge exists only where a reference attribute
(`from`/`to`/`next`/`parent`/…) names another node in the same
entry — with no real Skald corpus to prove node/edge spellings
against, unknown shapes show entry nodes and never fabricated
edges, and duplicate node identities are named (edges use the
first). 400 nodes shown, counts cover the whole file; no
structural graph editing — that stays in the Raw Form tree | Text
below, and Text mode pauses the identity fields.
An edited manifest save patches known fields into the original
document the same way (comments, formatting, declaration encoding
and unknown fields/elements survive; the text-mode seed shows the
document as authored), naming only the semantic drops patching
still causes (duplicate known fields, dropped version-element
attrs, non-bool `modifies_level`); a shape the trivia tree
refuses regenerates canonically with the lossy shapes named.
The export preview (and the export result) lists lossy shapes in
existing table/localization entries the export regenerates
canonically — trivia-preserved, carried entries and ModForge's own
canonical output never warn, so a foreign mod warns once, on its
first export. Unedited Lua, `.ent` and cfg saves are
byte-exact (BOM/CRLF/no trailing newline preserved); an edited cfg
save rewrites only the touched lines, spacing/markers/endings
elsewhere byte-preserved, and a non-UTF8 cfg byte-patches safely
unless a touched line itself holds non-UTF8 bytes (refused, named).
Prefab XML (`<Prefab>`) and `.cdf` character definitions get a typed
detail above the raw section — the delta over the generic tree, not a
second editor: object/attachment counts, one expandable row per object
(name, type/entity class) or attachment (`AName`, type; the `.cdf`
`<Model>` first), safe field edits in place (prefab `Name`/`Type`/
`EntityClass`/`Id`/`Pos`/`Rotate`/`Scale`, attachment `Type`/`AName`/
`Binding`/`Material`/`Flags`, model `File`/`Material` — only attributes
the file already carries; non-numeric transforms warn inline), child
sections listed, and model/material/texture references found in the row
clickable to their Browser kind (relations never load). Scene warnings
name the problem: a non-numeric transform, a duplicate attachment
`AName`, a prefab with no objects, a `.cdf` with no `<Model>`. Rows cap
at 100 shown (counts/warnings cover the whole file); everything else —
unknown elements/attributes included — stays in the Raw file Form tree |
Text below, and while Text mode is open the typed fields pause so the two
never race. Save/Save as/Clone below carry typed edits like raw ones,
patching only the edited field into the original bytes (comments,
layout and encoding preserved; the typed Prefab/`.cdf` models carry
the same trivia backing for programmatic edits). The same typed delta
covers the generic-registry families where the raw tree is painful:
`<BehaviorTrees>` (one row per tree, duplicate-name / missing-`<Root>`
warnings), level `<Objects>` (entity/object rows, transform fields
warned when non-numeric, duplicate `Id` and missing `EntityClass`
named, model/material refs clickable), unregistered `<database>`
tables (one row per section with its row count; duplicate/empty
sections named — registered tables keep their item editor), and
Mannequin companion XML (`<ControllerDef>`, `<TagDefinition>`,
`<FragmentDefs>`, `<mannequinConfig>`, `<MannequinPreview>`: section
entries as rows, fragment/tag identity from the tag itself where that
is how the file spells it, duplicates within a section named). Same
rules as Prefab/`.cdf`: whitelisted attributes the file already
carries only, 100 rows shown with counts/warnings over the whole
file, Text mode pauses typed fields, unknowns stay in Raw.
Scaleform `.gfx` UI movies and Bink 2 `.bk2` video show read-only header
metadata in the detail — format/version (GFX/CFX, KB2 revision), stage
size or dimensions, frame rate, frame count and duration, Bink audio
tracks (rate, stereo/mono, DCT/FFT) and flags — with corrupt or unknown
headers named as problems (wrong signature, truncated, declared length
mismatch, zero dimensions/rate, unknown revision), never silently
blank. Nothing is decoded: a compressed `.gfx` inflates only its first
bytes for the stage/rate fields, a `.bk2` over the preview cap reads a
4 KiB header prefix, and the hex dump stays in the raw section.
The CryEngine chunked model/animation family — `.cgf`/`.cga`/`.chr`/
`.skin`, companions `.cgfm`/`.cgam`/`.skina`/`.skinm`, and
`.caf`/`.dba`/`.anm` animation plus `.img` blend data — shows its `CrCh` chunk table the same
read-only way. Magic decides the variant, not the extension: a family
file starting `CryTek\0\0` instead (some `.anm`) is the CryTek
animation variant — recognized-not-decoded, with its embedded source
path / export date / author strings shown, and never flagged
`invalid-chunk-table`. `CrCh` files start `CrCh` + version `0x746` (whose
little-endian bytes read `46 07 00 00` — `F`, then 7) + chunk count +
table offset `0x10`, then 16-byte entries (type, version, id, size,
offset). Chunk counts are judged by the table fitting the file, not a
cap — real blend data carries 295556 chunks (`FacialAnimations.img`),
whose table is read as an 8 MiB-bounded prefix. The detail lists the version/count and up to 100 chunk rows
(known types named — mesh, material name, vertex colors — the rest
hex), with table problems named (wrong magic, truncated header/table,
payloads past EOF or overlapping the header/table/each other,
duplicate ids); an unknown version word is reported, not flagged.
Only a table-sized prefix of a large model is read and no geometry
or animation payload is decoded — that stays with Export GLB / the
external converter below. `--validate` runs the same table-bounds
check on loose and packed files (`invalid-chunk-table` warning).
`.cax` is not in that family: real `GeomCaches.pak` files start
`CAXCACHE`, so they classify as a geometry-cache binary with a
recognized-not-decoded note (hex in the raw section) and are never
flagged `invalid-chunk-table`.
Loose files save in place (Ctrl+S); pak entries **Save as…** or **Clone
into mod**, which copies to `<mod>/Data/<inner path>` (edited XML clones
the edited text — only for the file the edits belong to; cloning a
different file while edits are unsaved copies that file as-is and
warns; patch-table XML then gets its 0-byte `.tbl` shadow on
export, vanilla-named table XML packs XML-only).
**Extract to…** writes any file to a folder preserving its inner path.
Both confirm before overwriting. **Load files at startup** in Settings
builds the game-Data index ahead of time; opening the kind loads nothing.
Model files (`.cgf`/`.cga`, rigged `.skin`/`.chr`, and `.cdf`
characters) additionally get **Export GLB…** and **Open in Blender**
(model export stages 1–2): ModForge stages the model plus its
companions (`.cgfm`/`.cgam`/`.skina`/`.skinm` — companions are never
exported alone), resolves the `.mtl` (the model's embedded material
name first, then same-stem, then the folder's only `.mtl`; a missing
or ambiguous material is named in a warning, never silently
defaulted), stages its textures from this same loaded source with
split-DDS sets combined into one `.dds` (missing textures are named;
a mod model referencing vanilla textures needs the base-game Files
source loaded to resolve them), and runs an external **Cryengine
Converter** (`-glb -objectdir <staging> -embedtextures`, plus
`-material` when a material resolved) with a timeout and captured
output. The converter is GPL-2.0 and is only ever invoked as a
separate user-installed program — never bundled, copied or linked; a
KCD2 Blender Toolkit folder dropped in the tools folder is detected
for its converter only. Discovery order: the Settings converter path
(file or containing folder; set-but-missing is an error naming it),
`<config>/tools`, `<exe dir>/tools`, the exe folder, then `PATH`
(`cgf-converter` / `KCD2-Convertor` / …). The produced GLB is
validated (magic/version/length/JSON chunk) before success is
reported, staging is deleted afterwards, and an existing output file
confirms before overwriting. **Open in Blender** exports to
`<config>/model-exports/<stem>.glb` and launches Blender (Settings
path, tools folder, `PATH`, then the usual Windows/macOS install
locations) with a one-shot import script beside the GLB — no add-on
is installed and nothing is written into Blender's config.

Rigged `.skin`/`.chr` exports resolve and stage the skeleton (`.chr`
is its own; `.skin` tries an embedded `.chr` path, same-stem `.chr`,
a folder `.cdf` referencing it, then the folder's only `.chr` —
ambiguity and misses are named warnings, never guesses) and inject
missing UVs into the GLB only when provable from the `.skin` chunk
data (one mesh chunk, one referenced UV-shaped chunk, vertex count
matching the GLB's single primitive); anything else warns by name and
leaves the converter output untouched. A `.cdf` character exports
every `CA_SKIN` attachment as its own GLB (attachment `Material`
honoured, skeleton from `<Model File>` staged beside each part) into
a folder named by the chosen output stem, plus an explicit generated
`modforge-import.py` Blender script in that folder that imports all
parts, segregates physics/shadow proxies into a `ModForge Proxies`
collection hidden from renders, and merges duplicate armatures whose
bone sets match (differing armatures are kept and printed).
Non-`CA_SKIN` attachments and unresolved parts are named warnings;
stale GLBs in the folder are named and left in place. Rigged single
models likewise get a generated `<stem>.modforge-import.py` beside
the GLB, which **Open in Blender** then uses.

Round-trip compile (stage 3, Settings + `--compile-model` /
`--install-blender-addon`): **Install Blender add-on…** explicitly
installs ModForge's generated export add-on into a Blender addons
folder you pick (never installed silently; a differing existing
add-on is refused, `--overwrite` is the deliberate replace; enable
it in Blender Preferences > Add-ons). The add-on (also runnable as
a standalone script) exports static scenes as FBX and rigged
(armature) scenes as DAE plus a `modforge-model.json` sidecar —
material slots in order, helper-point empties (`slt_*`, `pck_ir_*`,
`plc_*`, `sharpening_center`), physics proxies, textures, skeleton
and inner-path scene properties. **Compile model (rc.exe)…** (or
`--compile-model <model.fbx|.dae> <mod-folder> [--rc <path>]
[--wine <path>] [--base <base.cgf|.skin>] [--overwrite]`) runs the
official `rc.exe` bounded (no shell, timeout, captured output;
discovery: Settings rc path, Steam-library/official-tools folders,
tools folder, `PATH`; detect-never-redistribute — never bundled)
to compile `.cgf`/`.skin`, DDS textures, `.mtl` in Blender
material-slot order (an rc `.mtl` with a differing material set is
kept verbatim and named) and, for rigged models with a skeleton
reference, `.cdf` against the original game skeleton. Helper/
physics chunks graft verbatim from a supplied base model only when
provable from the CrCh chunk data; anything ungraftable is a named
warning, never a silent drop. Output is loose mod files under
`<mod>/Data/Objects/…`, shipped by the normal export/pack path;
existing loose outputs refuse without overwrite confirmation.
Windows-first: `rc.exe` is a Windows binary, and Linux/macOS via
an explicitly configured Wine is unproven (the report says so).
🖥️🎮 Not yet verified with a real Modding Tools `rc.exe`, Blender
version, or in game (fake rc/Blender tests only); rc flags/output
placement and helper/physics behaviour are the first checks there.
🖥️ Model export stages 1–2 likewise not yet verified on
a real model, converter build or Blender version (none in the build
sandbox); converter flag/output-placement differences, skeleton
staging sufficiency, UV chunk shape and the Blender script are the
first things to check there.

*Technical:* core `files` module (parallel pak index, path-safe preserving
writes, `GenericXml` over the game-XML registry); model export is core
`model_export` (staging/resolution/discovery/bounded subprocess/GLB
validation, shared by the GUI actions and `--export-glb`).

#### ADB (Browser kind)

Browse and edit `.adb` Mannequin animation databases: the **Mod:**
selector picks base game Data (every `.adb` in the game paks, collected
in parallel across paks) or one mod's folder, or open a folder / single
pak / file. Picking a source loads nothing — click **Load adb** where
the list would be. Search matches path, fragment-group ids and
animation names. The detail pane has a **Form | Text** toggle at the top:
Text edits the whole `.adb` as XML with live validation (errors inline with
line/column, blocking switch-back/save/save-as/copy until fixed; lossy shapes
warn only for the fallback shapes below). The detail pane shows FragDef/TagDef, group/fragment/
blend counts and novel-shape warnings, and edits attributes throughout:
AnimDB root, fragment groups and fragments, AnimLayer/ProcLayer
entries (blend timings, animations, procedurals and their params), and
fragment blends with their variants. Pak entries are read-only in
place: **Save as…** or **Clone into mod** (`<mod>/Data/<inner path>`,
overwrite confirmed) writes a loose copy; loose files save in place
(Ctrl+S). **Load adb at startup** in Settings does the game-Data
collect automatically.

Edited saves patch only your edits into the original file
(round-trip stage 3), like Materials: comments, mixed text,
interleaved unknowns, layout, declaration encoding, BOM, CRLF
and UTF-16 survive, deleting a fragment/group leaves its
comments behind, moving one carries them, unedited save is
byte-identical; forgiving-loader-only shapes fall back to a
canonical reserialize with the **Edited save will drop/move**
warning. Smart `.adb` merge output inherits the vanilla (else
first source) document the same way — its comments/layout
survive the merge, deleted entries leave their comments in
place, and fragments inserted from non-base sources carry
their attached comments with them — and the merge provenance
note says which layout was written and how many comments
were carried.

*Technical:* typed `.adb` parser in core (unknown elements/attributes
preserved, numeric values verbatim; semantic round-trip);
`--scan-paks` counts fragments, `--audit-unused` reports novel shapes.

#### Scripts (Lua/.ent, Browser kind)

Browse and edit a mod's Lua, or switch the selector to **Base game** and
click **Load scripts** to read the vanilla scripts in `Data/Scripts.pak`
(read-only; copy one into a mod to change it). The Entities tab likewise
loads only on its **Load entities** button. For a mod: loose files under `Data/` and scripts inside
`Data/*.pak` (loose wins), entry point marked, syntax highlighting, live sanity
checks, missing-entry-point and missing-`Script.LoadScript`-target warnings, and a
*New entry point* button that creates `Data/Scripts/Mods/<modid>.lua` from a
template. Saving a pak script creates a loose override that export packs. The
editor autocompletes as you type: API tables and their functions (`System.` lists
them with signatures), method names after `entity:`, Lua keywords and standard
library, and identifiers defined in the current file. Arrow keys select,
Tab/Enter accepts (functions get `()` with the cursor inside), Esc dismisses.
No completion inside strings or comments. Long scripts scroll inside the
editor, not the page. A syntax problem is a clickable line/column link that
jumps to and selects the offending span. Unedited BOM/CRLF stays byte-exact;
editing normalizes the buffer (and the save) to LF.

The *Entities (.ent)* tab lists entity class definitions
(`Data/Entities/<Name>.ent`, loose or in a pak) and edits their `Name`,
`Script` path and `Invisible` flag, preserving any other attributes. Names
and script paths can be made up: create the `.ent` first and the Lua second,
or connect an existing script with the optional file picker. A missing script
is a warning with a *Create script* button (entity-class template, opened in
the editor immediately), never a rejection; when the script exists, *Open
script* jumps straight to editing it. No script at all is valid too, like
vanilla's area/volume classes. Edited `.ent` saves patch only the
changed attributes into the original document — comments, child
elements, CRLF and layout survive; only a shape the trivia tree
refuses (invalid `--` inside a comment, …) re-renders canonically
with the **Edited save will drop/move** warning naming the drops.
Loose `.ent` files pack into `data.pak` on export like other loose
Data files.

*Why:* complex mods (e.g. mercenaries-style, 100+ Lua modules) are mostly code;
the entry-point convention and load order are invisible until something breaks.

*Technical:* deliberately no Lua interpreter — a cheap checker (unterminated
strings/comments, block balance) plus reference checks. It will not catch logic
errors, and a loop missing its `do` goes unflagged. The API table behind
autocomplete (2,313 functions in 86 tables, up from 436 in 56) is generated
by `scripts/gen-lua-api.py` from three merged sources: Warhorse's official
ScriptBind documentation (`script_bind_2025_01_14`, shipped with the Modding
Tools; mirrored by [muyuanjin/kcd2-mod-docs](https://github.com/muyuanjin/kcd2-mod-docs)
and [tkhquang's KCD2Tools docs](https://tkhquang.github.io/KCD2Tools/script_bind/script_bind_2025_01_14/)),
call sites in the retail game's own Lua (`scripts/extract-lua-api.py` over
`Data/Scripts.pak`; snapshot in `scripts/lua-api-vanilla.tsv`, plus a few
manually added functions vanilla never calls), and a `lua_dump_state` dump
from the same mirror. Documented signatures win over inferred call-site
ones, so parameter names are the documented ones where the docs give them;
1,304 functions are confirmed in the retail game (vanilla call site or state
dump) and rank above documentation-only ones. Only API names and signatures
are taken from the docs — no description prose is copied, so the one-line
summary under a completion exists only for the manually documented few.

### Archive (Pack / Unpack / Re-pack)

Pack a folder into a `.pak`/`.zip`, unpack one back. The escape hatch for when you
want to look inside a pak yourself.

The **Re-pack** tab rewrites any supported archive — `.pak`, `.zip`, `.7z`, `.rar`,
`.tar`, `.tar.gz`/`.tgz`, plain `.gz` (format sniffed by magic bytes, not extension)
— as a `.pak` beside the input, with ModForge compression guidelines. Inner paths
(casing included; only `\` becomes `/`) and file contents are preserved exactly;
entries come out sorted. A non-`.pak` input writes `<stem>.pak`; when that already
exists — and always for a `.pak` input, whose output is itself — a popup asks:
rename the existing file to `<name>.pak.bak` and write the new pak, replace it in
place, or write `<stem>_repacked.pak` instead. An existing `.pak.bak` or
`_repacked.pak` is never overwritten; that choice is disabled (CLI: refused) until
you move it away. The result reports entry count and sizes before/after.
Headless spelling: `ModForge --repack <archive> [--backup|--replace|--suffixed]`
(the flag is required exactly when the popup would appear).

*Why:* mods shipped as `.zip`/`.7z`/`.rar`, or paks compressed with settings the
game streams badly from, become a proper pak without an unpack/repack round trip
through a folder — and without silently renaming inner paths to canonical casing.

*Technical:* paks are ZIP; writing is deflate level 9, streaming media
(`.ogg`/`.bk2`/`.mp3`) stored uncompressed like the official tool, sorted entries,
timestamps clamped to the ZIP epoch — deterministic output, same input → same
bytes. Large packs (8+ entries, 8-512 MiB) compress entries in
parallel and raw-copy them in order — same bytes, less wall time;
the compressed entries are held in RAM for that path. Otherwise pack
streams files from disk (the folder is never held in RAM)
and a source changing mid-pack fails read-back verification instead of
shipping torn bytes. Re-pack extracts through the same guarded readers as mod install (unsafe
paths, duplicate/case-colliding entries and zip bombs rejected before anything is
written; size/entry caps apply), writes and read-back-verifies the new pak beside
the output, and only then swaps it into place, so a failure leaves the original
untouched. Directory entries (incl. empty folders), symlinks and non-regular
entries are not carried; skipped symlinks/non-regular entries are named in the
result, never silently dropped. Encrypted archives are not supported (no password
prompt), and zip entries compressed with anything but deflate/store cannot be read.

### KCD Texture Exporter / Importer

One page, two directions. **Exporter:** the game's split textures
(`x.dds` + `x.dds.1…N` mip levels + `x.dds.a` alpha) assembled into TIFF — or
PNG/TGA with the format toggle — or one complete DDS, normal-map Z reconstruction,
gloss merge/separate. **Importer:** the reverse, PNG/TGA/TIFF/JPEG back into a split
DDS set, format profile picked from the file-name suffix (`_dif` BC7 sRGB,
`_ddna` BC5, `_id` bit-exact), packed normal maps unpacked, alpha/gloss split
back out to the `.a` companion, or one combined DDS instead of split parts.
Batch recursive with per-file error reporting, remembered settings. Same
engine as the `ModForge tex convert` / `ModForge tex import` CLI.

*Why:* CryEngine splits textures across files; normal image tools can't open them,
and the alpha channel lives in a separate file that has to be merged back for
editing and split out again for the game.

`ModForge tex info <file.dds>` reports dimensions, mips, the detected
format (BC type and sRGB from the header, not the name), companion
parts, odd-but-legal header notes (NPOT, short mip chain, cubemap)
and split-set problems (missing/extra/inert parts, mip sizes, alpha
dimension mismatch) — the same typed set diagnosis `--validate`
uses, so the three never disagree about a set.

*Technical:* BC1/BC3/BC5/BC7/RGBA8 via `rusty_dds`; ID maps stay bit-exact;
diffuse/emissive imports are tagged sRGB by format profile. Open question only
real game files can settle: whether BC5 `_ddna` normals are UNORM or SNORM —
`ModForge tex info` on a real file answers it.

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

### Merge mods

Combine loaded mods into one new mod, git-style. Selecting
exactly one mod switches the section to **Pak merge** instead:
Steam Workshop allows a single `.pak` in a mod's `Data/` folder
(the game itself allows many), so pak merge consolidates that
mod's Data paks into a new single-pak mod. Each pak is a merge
source — items/icons parsed from that pak only — plus a
loose-files source (loose `Data/` files, loose `Localization/`
files, root extras) so those pack in too; sources list in pak
load order (Data paks alphabetical by filename, nested paks
after top-level ones, root paks after Data paks, loose files
last), so *whatever*'s last-wins matches what the game loads
from the multi-pak mod. Config, localization text and manifest
fields belong to the mod once and carry over unchanged — they
never self-conflict per pak. Everything else is the ordinary
mod merge below: item-attribute conflicts, detailed
.adb/XML/Lua merge, identical dedupe, split-DDS units, the
0-byte `.tbl` guard, loose strategies, the manual editor and
provenance (sources are the pak filenames). Defaults are
`<title> (single pak)` / `<modid>_pak`, both editable; the
output id cannot be the original's (the usual collision check
refuses, nothing is overwritten). The merged mod exports
automatically as exactly one `Data/<modid>.pak` — staged,
loose and carried Data entries all land there, other Data
paks prune after their entries carry in, and a pak whose
entries cannot all land is kept with a warning instead of
being silently dropped; the export verifies one Data pak
remains and says so if not. One pak and no loose Data content
is already the Workshop form: the panel says so and Analyze
stays disabled. The original mod folder is never modified.
Headless, `--export <mod-id> --single-data-pak` (and
`--export-plan … --single-data-pak`) exports any mod in that
form without the merge. Merge order is
explicit: ticking a mod appends it to the order (numbered `#1`, `#2`,
… in the pick list), ↑/↓ reorder it, **All** takes list order and
**A–Z** sorts the selection by name, and **mod_order.txt order**
(installed mode) reorders the ticked mods to the game's
`Mods/mod_order.txt` order — the file is a whitelist (unlisted mods
are disabled in game, `#` comments whole-line or inline, entries are
modids or folder names, matched case-insensitively), so listed ticked
mods take file order, ticked-but-unlisted mods append alphabetically
with a note naming them, entries matching no installed mod and
duplicate lines warn by name, and nothing is ticked or unticked by
the preset. `;;` comments are also read as comments, defensively —
that syntax is claimed for the game but unverified, so a file using
it warns by name; ModForge writes `#` comments only. A missing
`mod_order.txt` (game loads alphabetically) says so and changes
nothing. Reordering invalidates the
analysis, and the shown order is the order *whatever* and conflict
defaults resolve in (later wins). **Find conflicts** (Analyze),
the merge build itself, and **Check merged result** all run on a
worker with a progress row (phase plus done/total within it —
loading sources, items, collecting/merging files, reading the
merged files…) and a **Cancel** button; the page stays usable
while they run, in installed and folder-source mode alike
(pak merge too). Cancelling stops at the next checkpoint and
writes nothing — the build only produces the merged mod in
memory, and export starts from a finished build — so the plan,
picks, selection and form stay exactly as they were. The same
holds for a result that lands after you moved on: if the
selection, picks, strategy or manifest form changed while
Analyze or the build ran, the landing is discarded with a
warning instead of overwriting your newer picks or exporting a
merge the page no longer shows. The export phase itself (merge
to a chosen folder, installed merge export, and ordinary Mods
exports) likewise shows phase progress with **Cancel** at phase
checkpoints (items/icons/localization/packing/pruning);
cancelling there is a named partial export — paks already
written stay recorded and the pre-export rollback backup is
named — never a silent half-state. The legacy **Merge .pak
files** section analyzes per source pak and merges per source
with the same progress row and Cancel; its destination pak
writes only after every entry is collected, so cancelling it
leaves no partial pak. The check's scratch-export step finishes
once started, and its Cancel disables there instead of promising
a stop it cannot do. unique or identical content
(items, config, text, icons, loose files under `Data/`/`Localization/` and
mod-root extras) merges on its own; disagreements are conflicts you resolve
per key/attribute/file — nothing is silently dropped. The same item id under
different paths in several mods is a duplicate-id conflict: keep both paths
(both load in game, as before) or keep one mod's version; identical rows
dedupe. Item collisions also offer **Bundle picks**: take one mod's whole
row (instead of picking attribute by attribute) and, with the per-pick
*take connected bundle* toggle — or the merge-wide default next to the
loose-file strategy, off unless you turn it on — its connected parts
default to that mod as one pick: localization keys in every language,
the icon as a whole split-DDS set, related rows (buffs, recipes,
presets, join rows) and referenced files, keeping the original ids (an
override, not a fresh-id clone). Before anything applies, the preview
lists every part winner vs loser with counts (follows / carried / only
in a loser / separate / missing), and each part is individually
uncheckable. A bundle pick only *defaults* the connected conflicts, so
it is always manually back-trackable: pick any connected conflict below
the other way and the explicit pick wins over the bundle; unchecking a
part leaves it manual; changing the base mod re-derives the defaults
without clobbering explicit picks or unchecked parts. A part a third mod
also changes is never swept along — it surfaces as its own conflict,
marked *separate* in the preview. Parts only in the winner are carried,
parts only in a loser are listed and kept (never silently deleted), and
referenced text/icons no source ships are noted as missing. Bundle
picks, unchecked/separate parts and explicit overrides are recorded in
`merge-provenance.txt`. **Localization fallback fill** is opt-in and off by
default (Settings default + merge-page toggle and chain field, seeded from
Settings): after the per-language merge, a key missing in a shipped
language is copied from the first language in your ordered fallback chain
that has it — the chain is yours to order (default `es, fr, de, en`) and
always ends in English, which is appended when missing; an unknown
language in the chain refuses the merge by name. A real translation is
never overwritten (an empty string counts as one), languages the merge
does not ship are not invented, and a filled value never fills another
language (sources are the merged pools, not a cascade). Filled keys are
marked as filled — count badge and per-language list in the plan, every
key with its source language in `merge-provenance.txt` — because the
copied text is not a translation, and whether the game itself falls back
to another language for a missing key is unproven; that is why this is
off by default and the filled text simply ships as ordinary text in that
language's pak. A 0-byte vanilla-named `.tbl` is dropped with a warning (it crashes
startup). Patch `.tbl` shadows/binary patch tables rename onto the merged
modid (`perk__big_perks.tbl` → `perk__all_perks.tbl`): identical shadows
from several sources dedupe at the renamed destination, differing binary
ones collide there like any loose file, and provenance lists the renames. Entries inside source `.pak` files merge like loose files:
table XML, icons and localization text already loaded merge through
items/icons/text, everything else (scripts, materials, audio, …) is
carried at its inner path through the same collision handling. Supported
kinds are everything a mod can ship: items/config/text/icons merge
semantically, and all other files — DDS textures, audio
(.ogg/.wav/.bank), materials, entities, Lua, unknown binaries —
merge as files, loose or pak entry alike. Animation databases
(`.adb`) shipped by several mods merge smartly instead of as one
whole-file pick: fragment groups by id, fragments by GUID, blends
by (from, to) and variants by (from, to, fromFrag), SubADBs by
file, attributes by name — identical entries dedupe, entries only
one mod has union in, and differing entries with the same key are
per-fragment conflicts (bulk "take everything from" works too).
The merge is 3-way against vanilla: the base-game copy is read
from the game `Data/` folder/paks, and each mod gets a column
per differing fragment/attribute with its tokens coloured
against vanilla — grey unchanged, green added, red deleted
(the deleted vanilla content, struck through, in place), blue
changed value (old→new). There is no vanilla column; the
colours say the same thing in less space. Columns are a
fixed readable width and scroll sideways (shift+scroll or the
bottom scrollbar) instead of squishing when many mods merge;
a mod that does not ship the file gets no column, and one
identical to vanilla throughout gets a narrow column (its
entries collapse to "= same as vanilla"). Entries identical
to vanilla never conflict and are never carried as changes —
the merged file is vanilla plus only the mods' real changes; a
change only one mod made auto-takes (still overridable per
entry, bulk "accept all auto" / "take this file from …" too),
and distinct changes from several mods are the conflicts you
pick. A fragment one mod lacks is not a deletion (mods are
often full copies from an older game version), so it stays.
Deletions are explicit in the entry itself: a token or
attribute a mod removed vs vanilla shows in red where it was.
Absences are not listed (an older-base mod can lack ~1,000
entries); they are only counted in `merge-provenance.txt`,
and a column with no side for an entry just says "absent".
The entry list is flattened into the page scroll (no nested
box): the page scrolls as a whole, shift+scroll moves the
columns sideways. The other conflict hunks (loose files
included) and the pak-merge conflicts below are flattened
the same way. After a merge finishes, its plan, conflicts,
picks and selection are cleared and a result toast shows —
the page is back to a fresh pick-mods state.
Without a vanilla copy the view degrades to mod-against-mod.
If the merged file ends up identical to vanilla, a warning
says it changes nothing in game.
Unknown sections/children are kept, never dropped; an `.adb` that
does not parse falls back to the whole-file conflict with a
warning, and the whatever/keep-all/sum-by strategies or an
explicit whole-file pick still override the smart merge. DDS textures
are not loose files: a differing texture at the same path — single
`.dds` or a split-DDS set (`tex.dds` + `.1`/`.a`/`.1a` mip parts, one
merge unit) — is always a manual texture conflict where you pick the
superior version, whatever the loose-file strategy says; identical
textures dedupe, and a texture is never half one mod's and half
another's. (An explicit per-file strategy pick on the card still
applies, e.g. keep-all renaming every part together.) Texture and
icon entries (DDS incl. split parts, PNG/TIF/…) are never dumped
loose into the merged folder: they pack raw — byte-identical, never
decoded/re-encoded, pak deflate only — into the merged mod's
`Data/<modid>.pak`, whether they came from a source pak, loose in a
source, or the icon pool. Merge always loads every icon into memory
for this (whatever the icon-preview setting says; the large-mod
confirmation still gates the memory), so icon counts and provenance
reflect the inventory instead of reading "0 icons loaded". Icons are
keyed by their inner mount path alone (case-insensitive, source pak
ignored), so two mods shipping different bytes at the same icon path
get the same manual texture conflict as any other DDS — never two
packed copies racing for one inner path; identical icons dedupe to
one packed copy. Scripts and other files keep their merge semantics
and land loose for export
to pack as usual. Identical checks compare size then a
streamed hash, so large files are never held in memory to prove they
match. Only
genuinely unmergeable entries (unsafe inner paths, unreadable paks,
0-byte vanilla `.tbl`) are skipped, each warned individually. Loose-file
collisions default to a manual per-file pick; automated strategies can
apply to all of them (or per file; DDS textures excepted, above): *whatever* (last mod in merge order
wins), *keep-all* (every version renamed `name__<modid>.ext` — good for
licences/docs, renamed game files won't load under the original path),
and *sum-by* (text files combined into one with a header and a section
per mod, binary falls back to keep-all — documentation form, the game
won't parse it). Identical files dedupe under every strategy, and the
provenance file records the strategy and original→merged mapping
(overwritten/renamed/combined versions named per file).
Any XML shipped by several mods merges in detail the same
way (not only known table shapes): elements keyed by
guid/id/name attributes (positional otherwise), attributes
and text three-way against vanilla — a mod extending a file
(e.g. extra `InventoryPresets` presets/items) and another
shortening it (removing presets) both auto-take where they
don't collide (removal vs. change conflicts; a lone reorder
of vanilla children auto-takes, distinct reorders conflict),
distinct changes to the same element or
attribute conflict per entry, and unparseable XML falls back
to the whole-file pick with a warning. Lua merges per diff
hunk against vanilla: non-overlapping hunks from several
mods auto-merge, overlapping distinct hunks conflict; without
a vanilla copy Lua stays a whole-file pick. Every file
conflict and detailed diff has a collapse button at the end
of its filename line and a collapsible **Edit merged result**
editor (collapsed by default): write the merged file
yourself — Lua glue code, hand-combined XML — and it ships
exactly as written, with Lua/XML validation shown live and
broken text warned about at build, never silently. A
sibling-row XML fragment (mod a's row plus mod b's row, no
single root) is accepted too: it wraps into its table
document (`<database><perk_companions>…`) so the shipped
file loads, and provenance notes the wrap.
Duplicate-id item conflicts (same class+id under several
paths) have the same editor under their candidate list:
seeded from a candidate row's XML (Start from: switches
source), the manual text ships as the resulting row(s)
instead of keep-both/one-mod's: one row, a sibling-row
fragment, the table group, or a whole `<database>`
document — every row in the text ships. Clear manual text
returns to the candidate picks, and unparseable row text
leaves the conflict unresolved, with the error naming the
offending row. Join tables key on their composite id, not
their first `*_id` attribute: `PerkCompanion` rows are
`perk_id+forward_perk_id` (like `PerkBuff` is
`perk_id+buff_id`), so several mods' `perk_companion__<mod>.xml`
patch tables auto-merge row by row instead of colliding as
"duplicate id 0" on `companion_type_id` (0 Horse / 1 Dog,
not part of identity — the same perk pair for both types is
a duplicate-id conflict to resolve or keep both).
Duplicate-row `_dup<N>` paks zero-pad
past 9 (`dup02`…`dup27`) whether newly generated or
preserved from a source mod, so lexicographic pak load
order stays numeric. Empty-id template rows (the
official tool's `<perk perk_id=""/>` placeholders, composite
ids with an empty part included) are not data: they never
load as items, never merge, and never export — counted in
a load/merge/export warning instead — so they cannot
keep-both into `_dup` paks whose template tables would
shadow the real ones, and a table holding only template
rows exports no file. Lua entry points merge too: the
game auto-runs only `Scripts/Mods/<modid>.lua`, so when
source mods ship entry scripts (`armdayperk.lua`,
`elp.lua`) the merged mod gets a generated
`Scripts/Mods/<merged_modid>.lua` loader that
`Script.LoadScript`s each shipped source entry in merge
order (originals byte-identical; siblings load via their
own entry, `.luaBACKUP` stays inert; provenance lists the
loader). Shipped Lua scripts are scanned for references
to a source mod id in string literals: an exact
`mods/<old_modid>/` path warns with a per-warning
**Force override to mods/<merged_modid>/** button
(replacement count shown; opt-in for that warning only,
string literals only, provenance notes the override),
while other mentions of the id and possible references
built from concatenated fragments (`"mods/".."armdayperk"`)
warn only and ship unchanged — they may be harmless log
tags or table names, so check them by hand. Comments and
code outside literals are never scanned or rewritten, and
`<old_modid>.lua` filename references do not warn (that
script ships at the same inner path). Without the
override a script ships byte-identical. Pak merge of one
mod generates no loader — its entry already has the right
name — and renaming a mod renames its entry script on
export/export-as. Manual
text is keyed by file path and survives re-analyze/reorder
(mod-index picks do not). The merged mod's name/id fields
only reset to defaults when they lose focus empty — deleting
the text while typing never fights you.
The merge form's manifest fields (name, id, author, version,
description) are editable before merging; empty author/version/
description keep the defaults (config user name, `1.0`, an auto
"Merged from: …" source listing). Supported game versions keep
only what every source claims. The merged mod
is a normal mod folder (manifest, patch tables, localization, packed
textures in its Data pak, loose files, plus a `merge-provenance.txt`
the game ignores): it reopens in the editor,
edits and exports like any mod, duplicate-id rows included. The provenance
file is the detailed merge result: sources in selection order with their
loaded item/config/text/icon counts, their all-kinds inventory and how
many loose files and packed textures each contributed, result totals
(packed textures counted apart from loose files, the latter broken
down into scripts/adb/materials/entities/audio), every resolved
conflict with its candidates and the pick/custom value that won, every
duplicate-id group (who ships it at which path, kept all / took one /
identical dedupe), every packed texture and loose file copied or generated with its source
(`Mods/<folder>/…`, or `<pak>:<inner path>` for pak entries; generated
files name the smart/detailed/sum-by/manual merge behind them), identical
files deduped and from whom they were copied/packed, loose-file collision
handling, the detailed `.adb`/XML/Lua entries (picked vs auto-took, real
deletions listed, absences counted), merge comment attachment
(fragments inserted from non-base sources carry their comments in
smart `.adb` and detailed XML merges, counted in provenance), and
every warning, skipped/dropped
entries included. Empty sections say `none`, so a missing section never
means "not checked". What is lost is only per-source provenance inside
the data itself for non-conflicting rows (which mod each such row came
from — the provenance file lists the sources and their counts, not every
row) and whatever a conflict pick dropped, which the conflict list names. Original mods stay untouched; a failed file copy aborts the export
and rolls back instead of shipping a half-merged mod. The merge
export then runs the mod checker over the merged folder it wrote
and summarises it in the export toasts (error/warning/info counts,
framework dependencies); **Check mod folder** in the Mod Editor
shows the exact entries. Before merging, **Check merged result**
runs that same checker over what export would produce — the
merged mod is built and exported to a scratch folder under the
config dir, checked, and the scratch deleted; nothing is
installed and no output folder is touched — and lists the
findings in the merge page, where they stay visible until the
picks, selection or output id change (then the check is marked
stale, never silently presented as current). It does not cover
conflicts with mods outside the selection; the Conflict Checker
scans those. The merge form also takes an **Output folder**:
empty installs the merged mod into the game's `Mods/` and
exports it there as before; a chosen folder instead exports the
bundle to `<folder>/<modid>/` through the same pipeline
(manifest, paks, provenance, post-merge check) without
installing it or adding it to the loaded mods, so it can be
imported or opened later like any mod folder. The destination
must be absent or empty and outside the game folder — a
non-empty `<folder>/<modid>/` is refused, never overwritten —
and a failed folder merge leaves the plan and picks in place
for a retry (any partial folder is named in the error).

**Folder source** merges a folder of unzipped mods
(`Source/<mod>/Data|Localization`) without installing them
into the game's `Mods/` first — a download folder, say.
Switch **Sources** to *Folder of unzipped mods*, pick the
source folder, and **Scan folder** (picking or typing never
scans on its own). Exclude masks are comma-separated
wildcards on folder names (`*` any run, `?` one character,
case-insensitive; `_*` and `.*` by default for
backup/hidden folders), applied on Scan. Every candidate
starts ticked in folder order — untick the exceptions
(select-all-except), reorder with ↑/↓, **All**/**None**/**A–Z**
as usual; exactly one ticked folder pak-merges it like one
installed mod. Everything that is not a candidate is listed
under **Skipped** with its reason, never silent: excluded
by a mask, not a folder (unzip archives first), no
`mod.manifest` and no `Data/`/`Localization/` (a folder
containing mod folders one level down says so — scan that
folder instead), an unsafe folder name, a symlink (never
followed, so nothing outside the source is read), or a
duplicate modid (the first folder in folder order wins and
is named, like the installed scan). A manifest-less folder
with `Data/`/`Localization/` still merges under its folder
name, load warnings badged on its row. From Analyze on it
is the ordinary merge above — conflicts, bundle picks,
strategies, **Check merged result**, provenance (sources
shown from the source folder's name down, no absolute
paths) — with every source read from its own folder, even
when an installed mod shares the modid. Originals are
never written and nothing outside the source folder is
touched; the output is the usual choice (install into the
game's `Mods/`, or an **Output folder** — which may sit
beside the sources but not inside a source mod folder,
where it would modify an original). Switching back to
*Installed mods* keeps each selection apart and resets the
plan, since the same modid can exist in both.

### Merge Paks

Merge many paks into one, git-style: entries that are unique or identical merge
automatically; entries with the same path but different content are *conflicts*
you resolve by picking the winning source. Text-like entries (XML, Lua, `.adb`,
cfg, txt, ini, json) also get the collapsible **Edit merged result** editor:
hand-write the merged entry and it ships verbatim under the entry's name,
resolving the conflict without a source pick; merely opening the editor
resolves nothing, and picking a source afterwards clears the manual text.
Binary entries stay pick-only. Merging is blocked until every
conflict is resolved — it never silently picks one. For arbitrary pak files;
consolidating one mod's paks is Pak merge above, which also
merges item rows, localization and detailed .adb/XML/Lua.

*Technical:* entries keyed by lowercased inner path, candidates compared by
size + FNV-1a hash (streamed per entry — planning never holds a whole pak
in RAM, and a corrupt/oversized entry fails planning with the strict
read's verdict); output sorted, first source's casing kept.

### Blacksmith recipe builder

One guided spec generates the whole bundle a forgeable recipe needs, instead
of five hand-kept tables drifting apart: a `Document` sketch row
(`BlacksmithRecipeId` pointing at the recipe), a `BlacksmithRecipes` row
(category tab, workpiece blank, minimum craftsmanship, ingredient and
product children), a hidden teaching `perk` (never level-granted; the
sketch teaches it), its `perk_script` row — plus `perk_recipe` when a
template carries one — and the `ui_nm_recipe_<slug>` /
`ui_in_recipe_<slug>` localisation rows the recipe's `UIName`/`UIDesc`
name. Rows export as patch tables (`BlacksmithRecipes__<modid>.xml`,
`item__<modid>.xml`, `perk__<modid>.xml`, `perk_script__<modid>.xml`), and
a `blacksmith-recipe-provenance.txt` in the mod root names every generated
row, file and key.

Shapes are derived from the game data ModForge already knows — the table
registry and, best of all, a **template**: picking a loaded vanilla or mod
recipe clones its rows shape-for-shape (unknown attributes and child
elements preserved, only ids, references, ingredients, products and text
keys substituted), so the generated rows match that source's exact
spelling. Without a template the registry-minimal shape is generated and
the plan warns that it is unverified against vanilla. Either way the
generated bundle still needs its in-game check: that the sketch teaches
the recipe and the forge lists and crafts it.

Every build starts as a **dry-run plan** naming each row, file and
localisation key. Collisions (a recipe/document/perk id or localisation
key the target mod or loaded pool already has) and ingredient/product ids
missing from the loaded item pool are named errors and block the build;
everything else — English-only localisation, a workpiece under an unusual
tab, no template, unverified references when no item pool is loaded — is a
warning. Localisation is English by default (other languages fall back to
the English text or the key until translated); per-language name/
description overrides and a copy-English-to-all-languages scope are spec
options. Applying validates the generated bundle (rows present once,
cross-references resolve, English keys defined, rows round-trip through
the table writer) and restores the mod untouched if that check fails.

In the app, the **Recipe builder** page is the guided form: target mod,
template picker, name/description/tab/workpiece/skill/icon, ingredient
and product rows (each section collapses on its own, each with its own
picker search and ✕ clear button), live validation list and plan
preview, and **Build into mod**. Templates, picker entries and
ingredient/product reference checks use **vanilla plus already-loaded
mods** — every template and picker row labels its source (`Vanilla` or
`Title (modid)`), so an item or recipe another mod defines can be an
ingredient, product or template. Opening the page loads nothing: a
metadata-only mod (or the base game) contributes only after you load it
from the page's **Load source** row, which goes through the shared load
queue; manual item ids always work, and without any template the
minimal shape is generated with its warning. Building edits the target
mod in memory (a metadata-only target full-loads at that deliberate
click); export writes the bundle like any other edit.

The plan preview has a **Form/Text** toggle. **Text** shows the
generated bundle as editable XML — one row element per generated row,
comment headers naming each destination file. Edits are validated like
the merge manual editor (sibling-row fragment, line/column parse
errors): the row set is fixed (edit contents, don't add/remove rows),
cross-references must stay coherent, and invalid text blocks both
switching back to Form and **Build**, with the buffer kept intact.
Valid text wins over the form for the generated rows until discarded
(**Discard XML edits**); ingredient/product references, collisions and
id shapes are rechecked against the loaded pools, so text can also fix
a form error. Localisation rows still come from the form — only their
keys follow the recipe row's `UIName`/`UIDesc` when you edit those.
Comments in the text are annotations and never ship.

Headless, the same build is `--blacksmith-recipe <mod-folder> <spec.json>
[--dry-run] [--json]` (Command line below). The spec is one JSON object —
unknown keys are named errors, never silently dropped:

```json
{
  "name": "Guild Sword",
  "description": "The sword every guild member forges once.",
  "category": "ShortSword",
  "workpiece": "sword",
  "min_skill": 3,
  "template_recipe_id": "r_vanilla_recipe_id",
  "ingredients": [{"item": "<item-guid>", "amount": 2}],
  "products": [{"item": "<item-guid>", "threshold": 40}],
  "localization_scope": "english",
  "localization": {"German": {"name": "Gildenschwert", "description": ""}}
}
```

`recipe_id` (default `r_<slug>`), `document_id`/`perk_id` GUIDs,
`perk_editor_name`, `icon` and per-row `extra_attrs` (verbatim attributes
for shapes the builder does not model; identity/reference overrides are
refused) are optional. A named `template_recipe_id` that cannot be found
in the configured game dir's `Tables.pak` is an error, not a silent
minimal-shape build.

*Technical:* core `blacksmith_recipe` — typed spec (zero-amount
ingredients and out-of-range product thresholds are unrepresentable),
template extraction from any loaded pool, plan/apply with snapshot
rollback, and a headless folder apply (backup, normal export pipeline,
folder checker, rollback on checker errors). The recipe-builder gap was
noted against KCD2 Recipe Builder by jigsawpizzle; no part of its bundled
catalogue is used — templates come from your loaded game data.

### Config (.cfg)

Edit the game's `user.cfg`/`autoexec.cfg`, any `.cfg`, or the current mod's
`mod.cfg`, with comments, blank lines, binds and order preserved. The game's
own `system.cfg` opens **read-only** (button in the page, or any file named
`system.cfg`): parsed like the rest so cvars can be viewed/searched/copied
with catalog details, but no edit, add, delete, comment-out or save — the
game owns it, so tweaks belong in `user.cfg`. The page
searches/filters the file, virtualizes long configs, and shows English details
for the selected setting. A **Form | Text** toggle at the top of the open
file edits the whole cfg as text (unknown lines stay raw, comments/binds
preserved, undo/redo across both modes, `system.cfg` read-only in both). Bundled details cover every configurable key in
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
Editor rows are uniform whatever the line kind, and every edit —
typing, delete/comment-out/enable buttons, adding lines, catalog
value picks, duplicate clearing/merging — is one undo/redo step.
Commented-out settings are amber and can be enabled in place; settings parked
inside a `/* … */` block stay parked, and enabling one inserts an active copy
after the block. Empty values, unknown keys and soft value warnings are flagged
without blocking save. Only `;` is a valid CryEngine cfg comment: `//` and
`#` lines make the game log an "invalid configuration line" error and ignore
the line (verified in-game), so ModForge parses them as comments, warns once
per kind per file (mod load, config editor, `--validate`), and rewrites them
as `;` on save/export — even an otherwise unedited save, surgically, keeping
spacing and line endings; a cfg with only `;` comments still saves
byte-for-byte. `--` comments are kept as written (their validity in the game
is unverified).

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
An edited save patches only the touched lines into the original bytes
(untouched spacing, comment markers, BOM, CRLF/LF endings and
trailing-newline shape byte-preserved; a rewritten setting renders
`cvar=value`, the form the game documents, keeping its line ending).
A value starting with `--`/`//` (`key = --flag`) is a value regardless of
spacing around `=`; only a marker after value content starts a comment, and
only paired quotes protect markers inside a value (an apostrophe in `don't`
does not swallow the trailing comment). A UTF-8 BOM is preserved on save and a
non-UTF8 file decodes lossily on load instead of loading as empty; an
edited save byte-patches untouched lines exactly and is refused only
when a touched line itself holds non-UTF8 bytes (saving `mod.cfg`
settings over a non-UTF8 file is still refused outright). `autoexec.cfg`/`user.cfg`
merge case-insensitively, user winning. The
English catalog is `assets/cfg/kcd2-cvars.en.tsv`; semantics follow CryEngine's
console/config documentation, with per-row cleanup.cfg/community-guide sources.

### Settings

Game directory (or mods-only folder, see above), author name, UI language,
auto-load game data on startup, Nexus mods folder, **Cryengine Converter
path** and **Blender path** for model export (empty = auto-discover:
tools folder, then `PATH`; a folder containing the tool also works —
see Files), refresh. **Load
textures/materials/audio/LUA/files/adb at startup** (grouped as Browser kinds) pre-load those kinds from the game Data folder
and work even when auto-load game data is off; each startup toggle has a
**Load now** button beside it while that kind is not loaded, replaced by
**Reload** + **Unload** once it is (game data, mods, textures, materials,
LUA, audio, files, adb). Unload frees the kind's data and returns its page
to the not-loaded state; it refuses while that kind has unsaved/unexported
work. Reloading/rescanning mods (Load mods, Refresh all, and the automatic
rescan after Install/Restore) preserves mods with unexported edits in
memory — including mods created/merged in memory that are not on disk yet —
and warns which ones it kept; clean mods take the scanned version, so
installs and external edits still appear. Files and Textures have independent indexes: loading or unloading
one never affects the other.
Opening a page or Browser kind never loads its data by itself:
without a startup toggle it shows an empty state with a Load button until
you click it, Load now here, or open a folder/file in the kind. Changing a
source/language selector never loads anything by itself. **Load mods at startup**
(on by default) scans the Mods folder; off, the Mods page says "no mods
loaded" (not "no mods found") with a **Load mods** button in the list area.
Likewise the Browser Items kind shows **Load items** in its list area while base-game
data is not loaded or while the selected mod is still metadata-only
(the mod scan loads manifest/config/inventory only; pools load on
demand — see Mods). Every
Load button and Load now (game data, mods, localization, scripts, entities,
materials, files, adb, audio) runs in the background: the window stays usable
with only the sidebar spinner showing, and results swap in when ready.
Every load queues instead of refusing while another load runs — Settings
**Load now**/**Reload**, **Refresh all**, Browser kind **Load** prompts,
**Load all kinds**, goto/relation Load buttons, mod pool loads: click as
many as you want (clicking through kinds included), they run one at a time
in click order, the button shows **Queued…** (click it again to cancel
that one) then **Loading…**; the same kind+source clicked twice dedupes,
Unload cancels a queued reload of that kind, and a load that cannot start
warns without dropping the rest of the queue. Item icons load with
game data (the old load-icons toggle is gone from Settings; the
`loadAllIcons` config key is still honoured when set by hand).
**Preview icons** in Settings (on by default, `previewIcons`)
controls list thumbnails/item icons only: off skips their decode
work and shows placeholders at the same row size; the detail big
preview is unaffected. From a terminal,
`ModForge --settings` shows current values and keys, and
`ModForge --set KEY=VALUE` updates one setting at a time
(e.g. `--set loadAllIcons=false`, `--set language=hu`). Author names the game
reserves (Henry, Hans, …) are rejected here instead of at export time.
Settings also has the **Check for updates on startup** toggle (inert while
`MODFORGE_NO_UPDATE_CHECK` is set) and shows how much disk `Trash/` and
`Backups/` use, with empty/clear buttons.

### Validate a mod

**Check mod folder** (Mod Editor) runs the checker on the mod's
folder on disk (on a worker thread, so a large mod does not freeze
the UI) and shows every finding with its exact entry;
importing a mod folder summarises error/warning counts and any
framework dependency in a toast first. Nothing is rewritten — there
is no silent fix.

`ModForge --validate <mod-folder> [--json]` checks one mod folder
without opening the GUI — for scripts/CI and for vetting a downloaded
mod before enabling it. It reports, sorted by severity with the exact
loose path or `Data/<pak>:<inner>` location: a missing/unparseable
`mod.manifest` (error), a 0-byte vanilla-named `Libs/Tables/**/*.tbl`
(error: it crashes game startup on 1.5.6, no XML fallback), table XML
that does not parse, row tags belonging to another table class inside a
table XML (`<perk>` rows inside `<buffs>` in `buff__<mod>.xml` — the
game database loader rejects the table; legitimately mixed tables like
`item` pass) and unreadable `Data/*.pak` files (errors), and as
warnings a non-empty `.tbl` (export does not pack loose binary
tables) — and as an error a non-empty `.tbl` whose binary structure
is inconsistent (header/row/string-blob sizes that do not add up;
loose and packed, read whole up to 64 MiB; an unknown format version
is not flagged, unknown is not proven broken), a vanilla-named table XML that overrides the whole vanilla
table instead of patching it (`__<mod>` suffix), empty-id
template rows (registered identity empty, composite part
included — ModForge ignores them on load/merge/export),
scripts under `Scripts/Mods/` with no
`Scripts/Mods/<modid>.lua` entry point (no Lua in the mod
runs; merge generates a loader, export renames the entry
on a modid rename), more than one top-level `Data/*.pak` (the game loads them
all, Steam Workshop allows a single Data pak — the finding points at
Pak merge on the Merge page), a patch table (XML or its `.tbl` shadow)
whose `__<suffix>` is not the manifest modid (merge/export rename the
`.tbl` suffix automatically), a `storm__<suffix>.xml` whose suffix is not the modid
(export renames the outer file), and a localisation patch that is not `text*__<modid>.xml`
(single-underscore `text_<modid>.xml` and non-vanilla `text_*.xml` stems
included; vanilla-named overrides like `text_ui_items.xml` pass) — the game
only applies/loads the `__<modid>` shapes, verified in its log, so the rest
silently never apply — the same inner path shipped in several Data paks
(the game opens paks lexicographically, only the last copy applies; the
finding names the winning pak), a `.gfx`/`.bk2` movie whose header
cannot describe a movie (wrong signature, truncated, declared length
mismatch, zero dimensions/frame rate, unknown Bink revision, audio
descriptors/frame index past EOF; 4 KiB prefix read, nothing decoded),
`//`/`#` comments in a shipped root `.cfg`
(the game rejects those lines; save rewrites them as `;`), a manifest modid outside the id rule (kept verbatim), a modid containing digits — digits are allowed (shipped mods use them, e.g. `zfast_forward_r3`) but warn in the mod editor, export checks and `--validate`, since lowercase letters and underscore are preferred; never blocked — and a main `.dds` shorter than a DDS header (128 bytes, so it cannot load as a texture) or with an invalid header — bad magic, wrong header/pixel-format size, zero dimensions, a mip count the dimensions cannot hold (only when the mip-count flag claims one — the field is otherwise unused), a FourCC format with no FourCC, or a DX10 header cut off/naming no format; only the first 148 bytes are read, loose or packed, and non-power-of-two dimensions pass. Split sets are checked for internal consistency from names, sizes and the main/alpha headers: the main payload must be a tail of the declared mip chain, each shipped part (`.dds.1`, `.dds.1a`, …) must be exactly its mip's size, extra parts beyond the chain and inert part names (`.dds.0`) are named, a set shipping some parts but missing others warns (the base game or another pak may supply them), and a shipped alpha companion (`.dds.a`) must have a valid header at the colour texture's dimensions. A main with no parts, a parts-only mip override, an absent alpha companion (opaque textures have none) and a declared chain shorter than a full chain to 1×1 are not flagged — a partial vanilla override looks exactly like that. A `.jpg`/`.jpeg` with an invalid DQT (quantization table) segment — table id/precision out of range, as the base game itself ships in one quest image — warns `invalid-image-header` (256 KiB header prefix, loose + packed); the big preview repairs the header bytes in memory and decodes it, the file is never rewritten, and an unrepairable one names the invalid DQT instead of a generic decode failure.
Localisation keys are checked too: keys referenced from table XML
(`UIName`/`UIDesc`/`UIInfo` and similar, plus `StringName`) that the
mod's own localisation does not define are a warning per referencing
file (count + sampled key names) — never an error, since the base
game or another mod may provide them and only then does the raw key
show in game. Keys the mod defines but no table XML references are
info per localisation source: they may deliberately override
base-game text or be used from Lua/dialog, which the scan does not
read, so they are not called dead outright. The harmless 0-byte
`__<mod>` patch-table `.tbl` shadow export generates is also info.
Mods authored against the KCD2Tools frameworks are recognised by
shipped file shape — a `SoundFramework/*.ini` pack, or Animation
patch files (`<database>__<modid>.adb`, `clipswaps__<modid>.xml`,
`*_controllerdefs__<modid>.xml`), loose or in a pak — and reported
as a dependency with the exact evidence paths and GitHub/Nexus
links, in the GUI check, the import toast, `--validate` text and
`--json` (`frameworks`). A dependency is not a finding and does not
change the exit code: whether the framework is installed is your
install, not this mod's defect (the Native (ASI) mods list does
recognise an installed framework runtime and links out). Nothing
is rewritten.

The authored files themselves are checked too
(`sound-pack-problem` / `animation-patch-problem` warnings, each
naming the section/key/element), against the upstream author docs
as tracked here: **Sound Framework v1.5.0 + Animation Framework
v1.2.0 (docs reviewed 2026-12-30)** — re-read their `MODDING.md`
guides and bump this line when upstream releases. Sound packs:
section-name shape, duplicate keys (only `ReplacesVoice` repeats),
sound/voice/adjust/mood section shapes, unknown keys named (they
may be newer than the tracked docs), referenced `Files=` present
beside the INI (loose or packed) in a playable format, event/bus/
space shapes, documented numeric ranges (volume/pitch/variation,
distances, instances, cooldown), voice recordings present in the
mod's `Localization` (loose `<language>/` tree or voice pak),
`TextKey` count (one shared or one per take) and definition in the
mod's localisation, `Display` shape and text presence, mood known
(default, defined by a pack in the mod, or named as possibly
another pack's) and `MoodStrength`/pose weights in range. Speaker
keys are not existence-checked (vanilla `soul_ui_name_*` keys are
the normal case). Animation patches: clipswaps root/swap shape,
duplicate/self swaps, controllerdefs sections/`Override` matching
and `Mode` values, patch `.adb` parse/section/option-key/`Mode`
shape, and the `__<modid>` suffix matching the manifest modid.
Anything the base game or another mod may provide warns as "not
in this mod", never as an error.

Authoring helpers: **Sound pack scaffold** in the Mod Editor (or
`--scaffold-sound-pack <mod-folder> [--apply]`) creates
`SoundFramework/<modid>_sounds.ini` with a commented sound +
voice-line starter, refusing to overwrite. `--anim-patch
<vanilla.adb> <modified.adb> <mod-id> <database>__<mod-id>.adb
[--apply]` exports an Animation Framework patch holding only what
the modified database changes vs vanilla — changed/new options
(matched by Tags/FragTags, GUIDs kept), `Mode="remove"` stubs for
deleted options, changed blend variants, new sub-databases;
identical groups are omitted whole (a copy would replace other
mods' changes upstream), option-count changes and unknown-section
differences are warned by name, and an identical database writes
nothing.

*Technical:* loose `Data/` files plus `Data/*.pak` entries are
classified from name + size alone (central directory); only table XML
is decompressed, for the well-formedness, dummy-row and
referenced-key checks. Defined keys come from
`Localization/<Language>_xml.pak` entries and loose
`Localization/<Language>_xml/*.xml`, unioned over every language
shipped (voice `<Language>.pak` and `Dialog/` audio are not text
localisation); the report header and `--json`
(`langKeysReferenced`/`langKeysDefined`) carry the distinct counts.
Export staging (`Data/_stage/`) is skipped; a shipped `_stage` folder anywhere else is content and is checked. Exit codes match the other headless
commands: 0 clean or warnings/info only, 1 on any error finding (or
an unscannable folder), 2 on usage errors. `--json` prints the same
findings machine-readably (severity, kind, path, origin, message).

**PTF converter** (`--convert-ptf`, and the convert offer in the
Check-mod-folder modal): a vanilla-named whole-table XML override
becomes `<table>__<modid>.xml` holding only the rows that differ
from the base game (Warbox "Save Patch" shape; whole differing
rows, never attribute-level patches — no source documents those
semantics). Loose and pak tables, registry identity (composite
keys included) with a guid/id/name generic fallback, unknown row
children carried verbatim, dummy empty-id rows dropped and
counted, a row-identical override dropped and named, the 0-byte
vanilla `.tbl` crash shadow dropped with it and the 0-byte patch
shadow generated, non-table XML and localisation patches
untouched. Dry-run plan first (exact files, changed/new/removed/
dummy counts, warnings); apply re-checks source fingerprints,
backs originals up, writes `ptf-conversion.txt` provenance,
re-runs the checker and rolls back on any failure or newly
introduced checker error. **Deletions are never guessed:** a
patch table has no known way to express removing a vanilla row,
so a table that removes rows stays a full override with the
removed rows named (`--removals keep-full`, the default), converts
anyway only on explicit `--removals drop` (removed rows come
back, warned), or refuses the whole conversion
(`--removals refuse`). A table deleting *every* vanilla row
(dummy rows do not count — the perk-exclusivity shape) always
stays whole except under `refuse`: whether a zero-row patch
deletes everything or is ignored is still unanswered in game.
Binary sibling `.tbl`, an existing patch of the same name,
differing duplicate rows, foreign rows and unparseable XML also
keep the table whole with the reason named; exit 1 whenever any
table was kept whole. 🎮 In-game validation owed: a converted mod
loads *and applies*, and the delete-all question.

## Command line

The same binary is a texture converter CLI:

```sh
ModForge tex convert path/to/Textures -r -o out/   # --png for PNG
ModForge --scan-paks [game-or-Data-dir]  # load every .pak under Data/ (recursive)
                                         # + loose files; per pak: parsed count,
                                         # items extracted, unparseable file names
                                         # filters: --summary --failed-only
                                         # --hide-skipped --grep TEXT --ext EXT --skip-ext EXT
                                         # --limit N (see --scan-paks --help)
ModForge --export-plan <mod-id> [--single-data-pak] [--allow-large-mod]
                                         # dry-run: what exporting would write/prune
                                         # (full-loads only that mod)
ModForge --export <mod-id> [--json] [--single-data-pak] [--allow-large-mod]
                                         # silent pack: exactly the GUI Export
                                         # (manifest/mod.cfg/paks/version bump);
                                         # refuses while the game runs or the
                                         # load skipped entries, unless
                                         # --allow-game-running /
                                         # --allow-incomplete-load is given;
                                         # duplicate modid folders refuse
ModForge --export-preset <name> [--json] # silent pack by preset name
ModForge --save-export-preset <name> <mod-id> [--allow-incomplete-load]
                                         # [--allow-game-running]: store a
                                         # preset in export-presets.json in
                                         # the config dir (hand-editable,
                                         # unknown keys preserved)
ModForge --list-export-presets [--json]  # saved presets, sorted
ModForge --delete-export-preset <name>
ModForge --list-mods [--json]            # mods in the configured game dir
                                         # (metadata + content inventory)
ModForge --conflicts [--json]            # files shipped by >1 mod (exit 1 if any)
ModForge --validate <mod-folder> [--json]  # manifest + PTF/table checks (exit 1 on errors)
ModForge --blacksmith-recipe <mod-folder> <spec.json> [--dry-run] [--json]
                                         # build a blacksmith recipe bundle
                                         # (sketch/recipe/perk/perk_script/
                                         # localisation) from a JSON spec;
                                         # vanilla pool from the configured
                                         # game dir validates refs and
                                         # resolves template_recipe_id;
                                         # backup + export + folder check,
                                         # rollback on failure; --dry-run
                                         # prints the plan, writes nothing
ModForge --repack <archive> [--backup|--replace|--suffixed]
                                         # rewrite .pak/.zip/.7z/.rar/.tar/.tar.gz
                                         # as a .pak beside it (ModForge
                                         # compression, inner paths verbatim);
                                         # choice flag required when the
                                         # output .pak already exists
ModForge --fix-ptf <mod-folder> [--apply] [--json]
                                         # exact fixable entries (0-byte
                                         # vanilla .tbl drop, empty-id
                                         # dummy-row clean, pak re-pack);
                                         # dry-run unless --apply, which
                                         # backs originals up under
                                         # config Backups/ptf-fix/ first
ModForge --convert-ptf <mod-folder> [--vanilla <path>]
                       [--apply|--dry-run] [--json]
                       [--removals keep-full|drop|refuse]
                                         # whole-table XML overrides ->
                                         # <table>__<modid>.xml patch
                                         # tables, only rows differing
                                         # from vanilla (game folder,
                                         # Data/, Tables.pak or extracted
                                         # tree; default: configured game
                                         # dir); dry-run unless --apply
                                         # (backups under config
                                         # Backups/ptf-convert/, checker
                                         # re-run, rollback on failure,
                                         # ptf-conversion.txt provenance);
                                         # exit 1 if any table kept whole
ModForge --export-glb <model> <output.glb> [--objectdir <root>]
                       [--converter <path>] [--blender <path>]
                       [--open-blender] [--overwrite]
                                         # model export headless:
                                         # .cgf/.cga/.skin/.chr -> GLB via an
                                         # external Cryengine Converter (never
                                         # bundled; converterPath/blenderPath
                                         # settings or discovery); .cdf ->
                                         # CA_SKIN part GLBs + Blender script
                                         # in a folder named by the output
                                         # stem; companions/skeleton/material/
                                         # textures resolve from --objectdir
                                         # (game, Data or mod folder), else
                                         # the model's folder; missing ones
                                         # are named; overwrite never implied
ModForge --scan-paks --snapshot snap.json  # game-patch regression snapshot;
                                         # later: --diff snap.json (exit 1 on
                                         # new parse failures)
ModForge --scan-paks --audit-unused      # accepted-but-unused data, grouped
                                         # by shape: XML with no typed items,
                                         # unknown table rows, all JSON, novel
                                         # .adb/.mtl shapes (--json for JSON)
ModForge tex import path/to/Edited -r -o out/
ModForge tex info rock_dif.dds
```

Exit codes for the headless commands are listed under
[Verification status](#verification-status); `--validate` in detail above,
`--settings`/`--set` under Settings.

## Things that are true everywhere

- **Pages use the window.** Main lists (Browser kinds, Config, Loadouts,
  STORM rules) size from the current viewport instead of
  fixed pixel caps, and Config rows/cards span the available width, so
  resizing the window actually gives the content room. Search/filter fields
  (Mods, Browser kinds, Config, catalog) have an ✕
  clear button when they contain text; Ctrl+F focuses the page search
  (in Browser, the active kind's search).

- **Keyboard & accessibility.** **F1** lists every shortcut. Tab /
  Shift+Tab moves focus in layout order; the focused control carries a
  2px accent ring on a fill its text stays readable on (egui styles
  focus with the *active* visuals — plain accent there put text at
  1.5:1). The one theme is dark; every text colour on the fills it is
  drawn on clears WCAG AA 4.5:1, pinned by a contrast test (muted text
  was 3.3:1 and was brightened). Icon-only buttons (✕, ❐) carry a real
  name as hover text and accesskit label, never the glyph alone.
  CJK/symbol text falls back to embedded subset fonts, then a system
  CJK font when present, so it renders without boxes on a bare install.

- **Nothing is written until export/apply.** Editing happens in memory; closing
  with unexported changes asks first. Export keeps rollback copies.
  Discard confirms clear dirty state only when the confirmed action actually
  succeeds (editor replaced, script read, load landed with the exact dirty
  state confirmed at spawn) — a busy-refused load or a missing target leaves
  the edits protected. Re-opening the already-selected script/file prompts
  like switching does; re-opening the mod/settings already being edited
  navigates without resetting the form.
- **Formats are the game's, unchanged.** Mod folders, manifests, patch tables,
  `mod_order.txt`, config files — a mod made here is a normal mod, and mods made
  elsewhere load here. Data formats match the original Java version too, so old
  configs/settings carry over.
- **Deliberate non-compliance:** paks stay deflated with vanilla origin names
  (`Tables.pak`, `data.pak`) instead of the Workshop's stored single
  `<modid>.pak` — the game allows hundreds of paks per mod, and origin names make
  conflicts readable. Source-mod paks from a merge consolidate into
  `<modid>.pak`. When you need the Workshop form, Pak merge (one mod
  selected on the Merge page) or `--export --single-data-pak` produces
  exactly one `Data/<modid>.pak`; **Check mod folder** / `--validate`
  warn when a mod ships more than one Data pak.
- **Safety caps:** archive entry count/size limits, a zip-bomb compression-ratio
  limit (>64 MiB expanding at >100:1, per entry where the format reports it and
  for the archive as a whole), symlink/hardlink/non-regular entries skipped,
  temp-file + atomic rename per extracted entry, path-escape protection,
  mod-id rule (`^[a-z][a-z0-9_]{0,63}$`) enforced before the game can ignore your mod.
- **Update check / network:** see [README.md](README.md#security-and-privacy). Local/dev
  builds never nag.

## Mod development and usage help

External references for making and understanding KCD2 mods:

- [Structure of a Mod](https://warhorse.youtrack.cloud/articles/KM-A-3/Structure-of-a-Mod)
  — Warhorse's official guide to how a KCD2 mod folder is laid out.
- [kcd2-mercenaries-mod documentation](https://github.com/Heragoga/kcd2-mercenaries-mod/blob/main/docs/README.md)
  — a community mod's docs, useful as a worked example of mod development and usage.

## Verification status

**Tested** = covered by automated tests in CI. **Manual** = GUI behaviour
tried by hand; the logic underneath is tested.

### Mods

| Feature | Status |
|---|---|
| Create / edit / import / delete mods, `mod.manifest`, export `.pak` | Tested (services), Manual (pages) |
| Install from `.zip .tar .tar.gz .tgz .gz` | Tested (incl. real GNU tar output, path traversal, truncated files, zip-bomb ratio, symlink-dir containment, atomic entry writes) |
| Install from `.7z` / `.rar` | Tested (7z archives, RAR caps/symlink rules; extraction caps, collisions, symlink skips) |
| Archive Re-pack tab + `--repack` (zip/7z/tar.gz → pak, pak backup/replace/suffixed, stored `.ogg`, unsafe/colliding/unsupported rejected) | Tested (core + CLI parsing), Manual (tab/popup) |
| Drag & drop archives onto the mod list | Manual |
| Delete → Trash, restore from Trash | Tested (logic), Manual (pages) |
| Rollback copy of `.pak` files before every export (newest 5) | Tested |
| Mod-id rule (lowercase letters + `_`), generated ids are valid | Tested |
| Install folder always equals manifest `modid` (stage + swap, no stale merge) | Tested |
| Recently opened mods, mod search, copy-id, per-mod Open, Open mod folder, Ctrl+F / Esc | Manual |
| Unsaved/unexported changes guard on close (window close and the red **Close** button under everything on Home share one `request_close` path; clean state closes immediately), and the popup lists the exact reason per dirty source (page + mod/item/file/cfg, loadout slot with Save-vs-Apply half) instead of a generic "unsaved changes" — one dirty-source table + one reason-string home drive quit guard, popup, recovery dump (same wording) and editor discard; matrix-tested per source; rescan/trash remap state by mod id (incl. modals) and preserve unexported mods; worker results verify their target mod by id before any success toast | Tested (dirty matrix, remap), Manual (close) |

### Data editing

| Feature | Status |
|---|---|
| Items, perks, buffs, buff parameters, localisation (16 languages), STORM rules/tasks | Tested (services), Manual (pages) |
| Item check against `item.xsd` + vanilla value ranges, GUID/name rules, duplicates | Tested |
| Friendly field labels, groups, help and price scaling (`FieldInfo`) | Tested (data), used by the item editor |
| "Henry's starting inventory" patch table | Tested (generator), Manual (menu) |
| Path-prefix (separate `.pak`) per item | Manual |
| Related items bundle (Perk ↔ PerkBuff ↔ Buff): copy/duplicate together with fresh random ids, references rewritten | Tested (logic), Manual (page) |
| Item list shows class + human name (`perk_name`/`buff_name`), search matches name | Manual |
| Copy console command (`wh_cheat_addItem`, `AddPerk`, `AddBuff`) from item detail/editor | Tested (command generation), Manual (button) |
| Animation database (`.adb`) typed parser: fragment groups/variants, anim/proc layers, procedurals (61 kinds), blend lists, SubADBs; semantic round-trip, novel-shape detection | Tested |
| `--scan-paks`: Lua/cfg/ini entries get a syntax check (broken scripts/configs report as failures, not parsed); a mid-pak failure keeps partial verdicts | Tested |
| `--scan-paks --audit-unused`: accepted-but-unused XML/JSON, unknown table rows and novel `.adb`/`.mtl`/format shapes grouped by signature with `Data/<pak>:<inner>` examples (`--json` too) | Tested |
| Headless CLI exit codes (`--scan-paks`, `--list-mods`, `--conflicts`, `--validate`, `--export-plan`, `--export`, `--settings`/`--set`, `tex`): 0 success, 1 runtime error or findings (new `--diff` failures, remaining conflicts, `--validate` error findings), 2 usage error (`--scan-paks` validates usage before checking the root exists), so scripts/CI can tell "called wrong" from "found something" | Tested |
| Typed parsers: blend spaces (`.bspace`/`.comb`), `Prefab`, CommandExecutor `Commands` (incl. rootless fragments), animation JSON entries (`CompressionPresets`/`DBATable*`), `.cdf` character definitions, Skald quest/dialog Database parser, generic game XML registry (115 roots: BehaviorTrees, level Objects, unregistered database tables, Head, chrparams, Mannequin companions, config/library tail); `.mtl` FeatureSlots/Decals/MaterialPropagationFlags/MaterialRef typed; `.mtl`/`.adb`/Prefab/`.cdf`/blend/command/Skald/GameXml/table/STORM/localization/manifest typed models carry trivia (edited save patches original bytes, rootless fragments keep fragment form); animation JSON carries a raw-token backing (ordered keys, trailing commas, number formatting, unknown keys preserved; duplicate keys canonical) | Tested |
| `.gfx` / `.bk2` header metadata in Browser Files + `--validate` header check (signature/length/dimensions/rate/audio descriptors, 4 KiB prefix, no decoding; truncation/flip sweeps never panic) | Tested (known-answer + corrupt fixtures); GUI not screenshot-verified |
| Prefab / `.cdf` typed detail in Browser Files: object/attachment rows, safe in-place field edits (transform shape warned), clickable model/material/texture refs, scene warnings; generic Raw Form tree \| Text remains the whole-file editor | Tested (summary/refs/warnings logic); GUI not screenshot-verified |
| BehaviorTree / level-Objects / database-table / Mannequin-companion typed detail in Browser Files: named rows, safe in-place field edits, clickable refs, duplicate/shape warnings; generic Raw Form tree \| Text remains | Tested (summary/refs/warnings logic); GUI not screenshot-verified |

### Load order and conflicts

| Feature | Status |
|---|---|
| Loadouts for 5 save files, `mod_order.txt` (atomic write) | Tested (logic), Manual (page) |
| Merge `mod_order.txt` order preset (whitelist semantics, `#`/inline comments, defensive `;;` with warning, folder/id entries, unlisted appended alphabetically, missing/duplicate named) + Loadouts enabled count, soft ≥120 cap warning (128-crash reports cited, never blocks) and select-for-merge | Tested (parse/preset/threshold logic); GUI not screenshot-verified |
| Summed buff parameters of a loadout | Tested (logic) |
| Conflict checker: Mods + Steam Workshop, whitelist, grouped report, export | Tested (logic), Manual (page) |
| Headless `--list-mods` / `--conflicts` (`--json` too; conflicts exit 1 when any remain after whitelist, for CI) | Tested |
| Headless `--export <mod-id>` / `--export-preset <name>` (`--json` report; presets in config-dir `export-presets.json` via `--save/--list/--delete-export-preset`, unknown keys preserved, malformed file errors naming it): same core `export_mod_full` as the GUI Export button (byte-identical folder vs the manual manifest/config/packing sequence, test-pinned), version bump only when exported paks changed and never on first export, game-running/incomplete-load refusals unless explicitly allowed, duplicate-modid folders refuse naming both | Tested (core + CLI parse + synthetic end-to-end) |
| PTF checker + headless `--validate <mod-folder>` (`--json` too): manifest parse, 0-byte vanilla `.tbl` crash class, patch `.tbl` shadow, binary `.tbl`, whole-table XML override, dummy empty-id template rows, missing Lua entry point, foreign row tags in table XML (perk rows in buffs), table XML well-formedness, unreadable pak, localisation keys referenced-but-undefined (warning, aggregated per file) and defined-but-unreferenced (info, per source), KCD2Tools Sound/Animation framework dependency detection with evidence paths + links (not a finding), truncated main `.dds` (<128 B header), invalid main-`.dds` headers (magic/sizes/dimensions/mip count/DX10, 148-byte prefix read) and split-DDS set inconsistency (main payload not a mip-chain tail, mis-sized/extra/inert parts, gated missing parts, broken/mismatched alpha companion; main-only, parts-only, absent alpha and NPOT pass) — loose + `Data/*.pak` entries, sorted/deduped findings, exit 1 on errors; GUI surface: Mod Editor **Check mod folder** (exact entries, worker thread) + import summary toast; `--fix-ptf` plan/apply (dry-run default, backups, changed-precondition skips reported) and the same fix offer in the Check-mod-folder modal (exact entries, Fix/Cancel); PTF converter `--convert-ptf` + convert offer in the same modal (dry-run plan, whole differing rows, removals keep-full/drop/refuse, delete-all always kept whole, backups + checker re-run + rollback, provenance file) | Tested (fixture folders/paks per class; converter: changed/new/removed/delete-all/identical/duplicate/dummy, loose+pak, case variants, rollback); GUI not screenshot-verified; converted mod applying in game 🎮 owed |
| Loose-file conflicts, loadout-filtered scan, loadout-apply conflict warning | Tested (logic), Manual (page) |
| `mod_order.txt` apply writes exactly the loadout (whitelist: unlisted removed + named, comments kept, `.bak` backup, empty = nothing enabled) | Tested (logic); empty-file game reading 🎮 unproven |
| Steam Workshop title lookup (cached, optional) | Tested with a fake fetcher; real network Manual |

### Textures

| Feature | Status |
|---|---|
| Split DDS assembly (`.1…N`), alpha companion (`.a`), BC1/BC3/BC5/BC7/RGBA8 | Tested |
| Texture Exporter/Importer one page: DDS→TIFF/PNG/TGA toggle, reverse PNG/TGA/TIFF/JPEG→split DDS (profile by suffix, normal unpack, gloss split-out) | Tested |
| Normal-map Z reconstruction, float TIFF | Tested – verify against a real normal map |
| ID maps stay bit-exact, raw DDS output, delete sources | Tested |
| Batch / recursive conversion with per-file error reporting | Tested |
| Icon PNG ⇄ DDS, import PNG/JPEG/TGA/BMP/WebP with automatic format profile (sRGB-tagged diffuse/emissive) | Tested |
| Item icons in the item list, replace icon from the item detail | Manual |
| Command-line tool `ModForge tex` (built into the app binary) | Tested |
| Drag & drop, remembered paths, taskbar flash | Manual |

### Settings, safety, updates

| Feature | Status |
|---|---|
| Game-folder validation, author-name rules, downloads folder | Tested (logic), Manual (page) |
| Steam auto-detection of the game folder, launch game via Steam | Tested (parsing), Manual (page) |
| Automatic mod version bump when an export changes the paks | Tested (logic), Manual (page) |
| Update notification once per version, opt-out (Settings toggle, env, properties; `--no-default-features` removes it) | Tested |
| Archives cannot write outside the target folder; size/entry limits | Tested |
| Official Modding Tool parity | Table-diff import (modified tables vs base game), loose Data files → data.pak, voiceover ogg → <Language>.pak (stored uncompressed), auto normalized name |
| Browser | Unified kinds (Files/Items/Storm/Localization/Textures/Audio/Materials/ADB/Scripts), one list + typed/raw detail sections per kind, navigation funnel (relations/Open in editor/Show in Files/history), row-kind raw anchor, Ctrl+F/arrow/Enter keyboard, one count/status/empty wording shape; kind switches keep loaded data and dirty edits | Tested (render/isolation/goto/history smoke), Manual (page) |
| Audio | Browse/play .ogg/.wav from the game install (Data + Localization voiceover), mod folders, folders or single paks; .bank containers listed/cloneable, not playable: search path/source, clone into mod (voiceover to Localization/, rest to Data/) / extract preserving inner path with overwrite confirm | Tested (collect), Manual (page) |
| Files | Browse/search all pak files (names+sizes index), preview text/XML/JSON/Lua or hex, structured XML tree edit, clone into mod / extract preserving inner path with overwrite confirm | Tested (core), Manual (page) |
| Textures (Browser kind) | DDS list preset, split-set assembly from pak/loose parts, decoded preview with dimensions, Save as PNG/TGA/TIFF, replace in place, whole-set clone/extract | Tested (assembly), Manual (page) |
| ADB | Browse/edit `.adb` animation databases from game Data paks, folders or single paks: search path/group/animation, edit root/group/fragment/layer/blend attributes, clone into mod; loose files save in place, pak entries Save as… a loose copy | Tested (parser/collect), Manual (page) |
| Materials | Browse/edit `.mtl` from game Data paks, folders or single paks: search path/shader/surface/textures, edit attributes, textures/TexMod, PublicParams and sub-materials; loose files save in place, pak entries Save as… a loose copy | Tested (parser), Manual (page) |
| Config (.cfg) | Comment/bind-preserving editor; English details for 487 bundled cvars, DumpCommandsVars import for the full game list, red duplicate/already-present highlighting, clear-duplicates, documented-vs-suggested value guidance |
| Skin / Hiding Groups | Patch .skin vertex-color alpha hiding groups, batch folders, generate missing color chunk |
| Merge Paks | Merge many paks into one; identical duplicates auto-merge, differing entries are conflicts resolved by picking the winning source |
| Scripts (Lua) | Browse/edit mod Lua (loose + in-pak), syntax highlighting, API autocomplete (tables, methods, keywords, file identifiers), entry-point template, LoadScript + syntax checks, entity (.ent) list/edit/create with script picker and open/create-script jump |
