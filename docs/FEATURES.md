# Features and verification status

**Tested** = covered by automated tests in CI (Rust: `native/tests`, Java: `src/test`).
**Manual** = Swing UI behaviour that has to be tried by hand; the logic underneath is tested.

## Mods
| Feature | Status |
|---|---|
| Create / edit / import / delete mods, `mod.manifest`, export `.pak` | Tested (services), Manual (pages) |
| Install from `.zip .tar .tar.gz .tgz .gz` | Tested (incl. real GNU tar output, path traversal, truncated files) |
| Install from `.7z` / `.rar` | Manual |
| Drag & drop archives onto the mod list | Manual |
| Delete → Trash, restore from Trash | Tested (logic), Manual (pages) |
| Rollback copy of `.pak` files before every export (newest 5) | Tested |
| Mod-id rule (lowercase letters + `_`), generated ids are valid | Tested |

## Data editing
| Feature | Status |
|---|---|
| Items, perks, buffs, buff parameters, localisation (16 languages), STORM rules/tasks | Tested (services), Manual (pages) |
| Item check against `item.xsd` + vanilla value ranges, GUID/name rules, duplicates | Tested |
| Friendly field labels, groups, help and price scaling (`FieldInfo`) | Tested (data), not yet used by the item editor |
| "Henry's starting inventory" patch table | Tested (generator), Manual (menu) |
| Path-prefix (separate `.pak`) per item | Manual |

## Load order and conflicts
| Feature | Status |
|---|---|
| Loadouts for 5 save files, `mod_order.txt` (atomic write) | Tested (logic), Manual (page) |
| Summed buff parameters of a loadout | Tested (logic) |
| Conflict checker: Mods + Steam Workshop, whitelist, grouped report, export | Tested (logic), Manual (page) |
| Steam Workshop title lookup (cached, optional) | Tested with a fake fetcher; real network Manual |

## Textures
| Feature | Status |
|---|---|
| Split DDS assembly (`.1…N`), alpha companion (`.a`), BC1/BC3/BC5/BC7/RGBA8 | Tested |
| Normal-map Z reconstruction, float TIFF | Tested – verify against a real normal map |
| ID maps stay bit-exact, raw DDS output, delete sources | Tested |
| Batch / recursive conversion with per-file error reporting | Tested |
| Icon PNG ⇄ DDS, import with automatic format profile | Tested |
| Command-line tool `modforge-tex` | Tested |
| Drag & drop, remembered paths, taskbar flash | Manual |

## Settings, safety, updates
| Feature | Status |
|---|---|
| Game-folder validation, author-name rules, downloads folder | Tested (logic), Manual (page) |
| Update notification once per version, opt-out | Tested |
| Archives cannot write outside the target folder; size/entry limits | Tested |
