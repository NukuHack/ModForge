# Parity with the two C# projects

Legend: **✅ tested** = automated test ran green in the dev sandbox · **🟡 written, not run** = code exists but could not be
compiled/run there (Swing UI needs lombok/FlatLaf from Maven Central, which the sandbox cannot reach; syntax-checked only) ·
**➖** = not implemented in the original either.

## Kamzik123/KCDTextureExporter

| Original feature | Status | Notes |
|---|---|---|
| Combine `x.dds` + `.1…N` mip files | ✅ | synthetic split sets; real KCD assets not available in the sandbox |
| `.a` alpha companion (header without `DDS ` magic, own `.Na` mips) | ✅ | merge into alpha or `_alpha.tif` |
| BC5 normal map: Z reconstruction, float TIFF, channel order, 2.2 packing | ✅ | copied from the original; **verify against a real normal map** (the maths looks off for UNORM BC5) |
| `*_id` textures | ✅ | deliberately *bit-exact* (original round-tripped through float) |
| Raw DDS output (complete mip chain) | ✅ | written via temp file + rename |
| Delete source files | ✅ | only after a successful conversion |
| Single file or whole folder, optional recursion, output folder mirrors sub-folders | ✅ | |
| Output to a single `.tif` file | ✅ | |
| Parallel batch | ✅ | errors are now reported (the port used to swallow them) |
| "No .dds found" error | ✅ | |
| Drag & drop onto input/output boxes | 🟡 | `KCDConverterPage` |
| "Remember paths" + remembered options | ✅ logic / 🟡 UI | `KcdPrefs` |
| Flash taskbar when done | 🟡 | `java.awt.Taskbar`, no-op where unsupported |
| DDS handling via DirectXTex | ✅ | replaced by rusty_dds (pure Rust, JNI) |

## Destuur/ModForge

| Original feature | Status | Notes |
|---|---|---|
| Create mod, `mod.manifest`, folder structure | ✅ existing | Java rework had it; not re-verified |
| Export `.pak` (data + localisation + STORM) | ✅ existing | not re-verified |
| Edit all item types (armor, weapons, ammo, food, keys, …) | ✅ existing | Java covers every C# type plus more (`ItemEntry`) via one generic editor |
| Perks / Buffs / buff parameters | ✅ existing | |
| Localisation editor, 16 languages | ✅ existing | |
| STORM rules / selectors / operations / tasks | ✅ existing | more complete than the C# version |
| Icons (PNG ⇄ DDS) | ✅ | native codec |
| User mods vs. external mods | ✅ existing | "Editable"/"External" tag |
| Delete mod | ✅ existing | (the C# `DeleteMods` was an empty stub) |
| **Mod loadouts** – 5 save slots, drag/ordering, saved | ✅ logic / 🟡 UI | `Loadouts`, `LoadoutsPage` |
| **`mod_order.txt`** | ✅ | atomic write; old Java version was a stub marked "IDK what this is" |
| Buff-parameter summary of a loadout | ✅ logic / 🟡 UI | now grouped by *(stat, operation)* instead of stat only |
| **Install mod from archive** `.zip .tar .gz/.tgz` | ✅ | incl. real GNU tar output, zip-slip, truncated/garbage input |
| Install from `.7z` / `.rar` | 🟡 | commons-compress / junrar; not exercisable offline |
| Drag & drop archives onto the mod list | 🟡 | |
| Settings: game-folder validation (`Data`, `Localization`, `Data/Tables.pak`) | ✅ logic / 🟡 UI | |
| Settings: author-name rules | ✅ logic / 🟡 UI | |
| Settings: Nexus/downloads folder | 🟡 | opens the install dialog there |
| Recent-mods list | ➖ | in the C# README, not in its code |
| Blazor/MudBlazor look & WPF host | ➖ | replaced by the Swing UI by design |

## Fixed on the way
- Settings page showed empty fields and could overwrite the saved config with blanks.
- `ModService.init` could put `null` into the mod list.
- Batch conversion hid failures.

## realpawski/KCD2-ModMaster (Python/Qt, ~20k lines)

ModMaster is mostly a *different product* (Windows-only; Blender/CGF/Substance bridge, 3D viewport, creature maker,
in-game Lua menu, asset browser, self-updater). Only its item/mod-building core overlaps with this app, and that is
what was ported.

| ModMaster feature | Status | Notes |
|---|---|---|
| Item validation against the game's own `item.xsd` (+ attributes seen in vanilla rows) | ✅ logic / 🟡 UI | `ItemCatalog`, `ItemValidator`; shown as an "export anyway?" dialog |
| Vanilla value ranges ("above highest vanilla value") | ✅ | warnings only |
| Canonical GUID, NCName, bool/int/float checks, required attributes | ✅ | |
| Override-vs-new detection, vanilla name clash, duplicates inside a mod | ✅ | |
| Friendly labels, groups, help text, price shown in groschen (÷10) | ✅ data / ➖ not yet in `ItemEdit` | `FieldInfo` (56 attributes) |
| Mod-id rule (lowercase letters + underscores), id slug/generation | ✅ | rule confirmed from the Nexus/Vortex docs; the old Java code generated ids with digits |
| Delete = move to Trash (recoverable), containment/symlink checks | ✅ logic / 🟡 UI | `ModTrash` |
| "Add to Henry's starting inventory" (`InventoryPreset__<modid>.xml`) | ✅ logic / 🟡 UI | right-click item → toggle |
| Item workspace, base-item picker, override/reset | ➖ not ported | the Java editor already edits vanilla items in place |
| Build digest → automatic mod version bump | ➖ not ported | |
| Owned-only install marker + rollback snapshot | ➖ not ported | Java build writes into the mod's own folder only |
| Asset browser, 3D preview, Blender bridge, CGF/skin compiler, Substance, creatures, Lua menu | ➖ out of scope | Windows-only, tool-chain heavy, different product |
| Self-updater, installer | ➖ out of scope | |

## maximusmaltby/KCD2MCC (Mod Conflict Checker, C#/WinForms)

Reimplemented in Java (the original repo has no license, so no code was copied). Page: **Conflict checker**.

| KCD2MCC feature | Status | Notes |
|---|---|---|
| Scan `Mods/` and the Steam Workshop folder for files shipped by more than one mod | ✅ | reads inside every `.pak` |
| Workshop folder found without the Windows registry | ✅ | derived from the game path (`steamapps/common/<game>` → `steamapps/workshop/content/1771300`); works on Linux/macOS |
| Mod names from `mod.manifest`, then Steam Workshop title, then folder | ✅ logic / 🟡 online lookup | titles are cached on disk, numeric ids only, 5 s timeouts, optional checkbox |
| Ignore `ptf` folders and paks that only hold `*__*.xml` patch tables | ✅ | |
| Same mod shipping a file in two paks is not a conflict | ✅ | |
| Whitelist (hides a conflict if any involved mod is whitelisted) | ✅ logic / 🟡 UI | same rule as the original (its code, not its comment) |
| Grouped results ("conflict group #n"), counts, export to `.txt` | ✅ logic / 🟡 UI | groups sorted by size |
| Remembers whitelist | ✅ | |
| Dark WinForms look, DWM title bar | ➖ | replaced by the app's own UI |

Differences / improvements: two mods with the same display name are told apart by folder; unreadable paks are
reported as warnings instead of silently skipped.
