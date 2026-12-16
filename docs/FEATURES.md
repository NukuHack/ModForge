# Features and verification status

**Tested** = covered by automated tests in CI (`crates/*/tests` + unit tests).
**Manual** = GUI behaviour that has to be tried by hand; the logic underneath is tested.

## Mods
| Feature | Status |
|---|---|
| Create / edit / import / delete mods, `mod.manifest`, export `.pak` | Tested (services), Manual (pages) |
| Install from `.zip .tar .tar.gz .tgz .gz` | Tested (incl. real GNU tar output, path traversal, truncated files) |
| Install from `.7z` / `.rar` | Tested (7z archives, RAR caps/symlink rules; extraction caps, collisions, symlink skips) |
| Drag & drop archives onto the mod list | Manual |
| Delete → Trash, restore from Trash | Tested (logic), Manual (pages) |
| Rollback copy of `.pak` files before every export (newest 5) | Tested |
| Mod-id rule (lowercase letters + `_`), generated ids are valid | Tested |
| Install folder always equals manifest `modid` (stage + swap, no stale merge) | Tested |
| Recently opened mods, mod search, copy-id, Ctrl+F / Esc | Manual |
| Unsaved/unexported changes guard on close; rescan remaps state by mod id | Manual |

## Data editing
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
| Animation database (`.adb`) typed parser: fragment groups/variants, anim/proc layers, procedurals (61 kinds), blend lists, SubADBs; lossless round-trip, novel-shape detection | Tested |
| `--scan-paks --audit-unused`: accepted-but-unused XML/JSON, unknown table rows and novel `.adb`/`.mtl`/format shapes grouped by signature with `Data/<pak>:<inner>` examples (`--json` too) | Tested |
| Typed parsers: blend spaces (`.bspace`/`.comb`), `Prefab`, CommandExecutor `Commands` (incl. rootless fragments), animation JSON entries (`CompressionPresets`/`DBATable*`), `.cdf` character definitions, Skald quest/dialog Database parser, generic game XML registry (115 roots: BehaviorTrees, level Objects, unregistered database tables, Head, chrparams, Mannequin companions, config/library tail); `.mtl` FeatureSlots/Decals/MaterialPropagationFlags/MaterialRef typed | Tested |

## Load order and conflicts
| Feature | Status |
|---|---|
| Loadouts for 5 save files, `mod_order.txt` (atomic write) | Tested (logic), Manual (page) |
| Summed buff parameters of a loadout | Tested (logic) |
| Conflict checker: Mods + Steam Workshop, whitelist, grouped report, export | Tested (logic), Manual (page) |
| Loose-file conflicts, loadout-filtered scan, loadout-apply conflict warning | Tested (logic), Manual (page) |
| `mod_order.txt` apply preserves comments/other entries, backs up, empty = alphabetical | Tested |
| Steam Workshop title lookup (cached, optional) | Tested with a fake fetcher; real network Manual |

## Textures
| Feature | Status |
|---|---|
| Split DDS assembly (`.1…N`), alpha companion (`.a`), BC1/BC3/BC5/BC7/RGBA8 | Tested |
| Texture Exporter/Importer one page: DDS→TIFF/PNG toggle, reverse TIFF/PNG→split DDS (profile by suffix, normal unpack, gloss split-out) | Tested |
| Normal-map Z reconstruction, float TIFF | Tested – verify against a real normal map |
| ID maps stay bit-exact, raw DDS output, delete sources | Tested |
| Batch / recursive conversion with per-file error reporting | Tested |
| Icon PNG ⇄ DDS, import PNG/JPEG/TGA/BMP/WebP with automatic format profile (sRGB-tagged diffuse/emissive) | Tested |
| Item icons in the item list, replace icon from the item detail | Manual |
| Command-line tool `ModForge tex` (built into the app binary) | Tested |
| Drag & drop, remembered paths, taskbar flash | Manual |

## Settings, safety, updates
| Feature | Status |
|---|---|
| Game-folder validation, author-name rules, downloads folder | Tested (logic), Manual (page) |
| Steam auto-detection of the game folder, launch game via Steam | Tested (parsing), Manual (page) |
| Automatic mod version bump when an export changes the paks | Tested (logic), Manual (page) |
| Update notification once per version, opt-out (Settings toggle, env, properties; `--no-default-features` removes it) | Tested |
| Archives cannot write outside the target folder; size/entry limits | Tested |
| Official Modding Tool parity | Table-diff import (modified tables vs base game), loose Data files → data.pak, voiceover ogg → <Language>.pak (stored uncompressed), auto normalized name |
| Audio | Browse/play .ogg/.wav (rodio) |
| Materials | Browse/edit `.mtl` from game Data paks, folders or single paks: search path/shader/surface/textures, edit attributes, textures/TexMod, PublicParams and sub-materials; loose files save in place, pak entries Save as… a loose copy | Tested (parser), Manual (page) |
| Config (.cfg) | Comment/bind-preserving editor; English details for 487 bundled cvars, DumpCommandsVars import for the full game list, red duplicate/already-present highlighting, clear-duplicates, documented-vs-suggested value guidance |
| Skin / Hiding Groups | Patch .skin vertex-color alpha hiding groups, batch folders, generate missing color chunk |
| Merge Paks | Merge many paks into one; identical duplicates auto-merge, differing entries are conflicts resolved by picking the winning source |
| Scripts (Lua) | Browse/edit mod Lua (loose + in-pak), syntax highlighting, API autocomplete (tables, methods, keywords, file identifiers), entry-point template, LoadScript + syntax checks, entity (.ent) list/edit/create with script picker and open/create-script jump |
