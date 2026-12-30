# ModForge

[![build](https://github.com/NukuHack/ModForge/actions/workflows/build.yml/badge.svg)](https://github.com/NukuHack/ModForge/actions/workflows/build.yml)
[![latest release](https://img.shields.io/github/v/release/NukuHack/ModForge)](https://github.com/NukuHack/ModForge/releases/latest)

A desktop toolkit for **Kingdom Come: Deliverance II** modders: edit game data and
localisation, build mods into ready-to-use `.pak` files, manage load order, find mod
conflicts, and convert the game's textures.

Single native binary (pure Rust, no Java/runtime to install) for Windows, Linux and
macOS, x64 and ARM.

## Download

Get the package for your system from the
[latest release](https://github.com/NukuHack/ModForge/releases/latest) — the release
page explains which file to pick and the first-start warnings on Windows/macOS.
Verify a download against `SHA256SUMS.txt` on the release page, or its build
provenance with `gh attestation verify <file> --repo NukuHack/ModForge`.

On first start open **Settings** and select your Kingdom Come: Deliverance II folder
(the one containing `Data`, `Localization` and `Mods`), or use **Detect via Steam**.

## What it does

Mods (create/import/export `.pak`, install archives, Trash, rollback copies),
item/perk/buff/localisation/STORM/Lua editors with validation and undo,
loadouts, conflict checker + Merge Paks, texture export/import, a unified
Browser (Files/Items/Storm/Localization/Textures/Audio/Materials/ADB/Scripts
kinds, each with its own editor or a generic file view — search/preview/
edit/clone any pak file, DDS preview, audio player, model export to GLB /
Open in Blender via an external converter), and a
comment-preserving config editor.

Page-by-page guide and verification status: [docs/GUIDE.md](docs/GUIDE.md).
Ideas not yet implemented: [docs/ROADMAP.md](docs/ROADMAP.md).
All docs: [docs/](docs/README.md).

## Command line

The same binary is a headless CLI (texture conversion, pak scanning/audit,
mod list/conflicts/validate, export dry-run):
[docs/GUIDE.md](docs/GUIDE.md#command-line).

## Privacy

No telemetry, no accounts, no tracking; two optional network calls
(update check, Steam Workshop titles), both removable. Details:
[docs/README.md](docs/README.md#security-and-privacy).

## Where ModForge keeps its files

| Where | What | When |
| --- | --- | --- |
| Windows `%APPDATA%\ModForge` · macOS `~/Library/Application Support/ModForge` · Linux `~/.config/modforge` (or `$XDG_CONFIG_HOME/modforge`) | ModForge's own folder (everything below lives here) | Created on first start |
| `userconfig.json` | Settings (game folder, language, startup loads, …) | Saved from Settings / `--set` |
| `loadouts.properties` | Saved loadouts | Saving a loadout |
| `Trash/` | Deleted mods, restorable | Deleting a mod |
| `Backups/` | Rollback copies of exported mods | Every export |
| `modforge.log` | App log | Every run |

## Build from source

Rust 1.95+; full setup, contributing, translations and CI/releases:
[docs/README.md](docs/README.md#development-and-contributing).
How the pieces fit together:
[docs/README.md](docs/README.md#architecture).

## Credits

- [Kamzik123/KCD2HidingGroupsEditor](https://github.com/Kamzik123/KCD2HidingGroupsEditor)
  — the Skin / Hiding Groups editor is a port of this tool, verified against its code.
- Community tools ModForge builds on ideas from:
  [Destuur/ModForge](https://github.com/Destuur/ModForge),
  [Kamzik123/KCDTextureExporter](https://github.com/Kamzik123/KCDTextureExporter),
  [realpawski/KCD2-ModMaster](https://github.com/realpawski/KCD2-ModMaster),
  [maximusmaltby/KCD2MCC](https://github.com/maximusmaltby/KCD2MCC),
  [KCD2 Mods Merger with GUI](https://www.nexusmods.com/kingdomcomedeliverance2/mods/2894)
  by ffregad18 (folder-source merge).
- Cvar semantics follow the official
  [CryEngine console/config documentation](https://www.cryengine.com/docs/static/engines/cryengine-3/categories/1638401/pages/1605736);
  bundled English cvar notes keep per-row cleanup.cfg/community-guide sources.
- The official [Warhorse modding documentation](https://warhorse.youtrack.cloud/articles/KM-A-1)
  — thanks to the Warhorse developers for documenting the mod format, and to the
  KCD/KCD2 modding community for everything learned by taking the game apart.
- Lua autocomplete data: API names and signatures from Warhorse's official
  ScriptBind documentation (`script_bind_2025_01_14`, shipped with the KCD2
  Modding Tools), via the [muyuanjin/kcd2-mod-docs](https://github.com/muyuanjin/kcd2-mod-docs)
  mirror (also hosted by [tkhquang/KCD2Tools](https://tkhquang.github.io/KCD2Tools/script_bind/script_bind_2025_01_14/)),
  merged with vanilla call sites and the mirror's `lua_dump_state` dump by
  `scripts/gen-lua-api.py`. No documentation prose is copied.
- Model export (stage 1) invokes a user-installed
  [Cryengine Converter](https://github.com/Markemp/Cryengine-Converter)
  (GPL-2.0) as a separate program — never bundled, copied or linked —
  and can launch Blender with a one-shot GLB import script. The pipeline
  design follows the references above, in particular
  [KCD2-ModMaster](https://github.com/realpawski/KCD2-ModMaster) (MIT);
  no ModMaster code is copied. A
  [KCD2 Blender Toolkit](https://github.com/LuneMods/KCD2-Blender-Toolkit)
  folder is detect-only (its converter is found in the tools folder;
  the toolkit itself is not copied or invoked as an add-on).
- Native (ASI) mod recognition and the Sound/Animation Framework
  authoring checks follow the layouts documented by
  [tkhquang/KCD2Tools](https://github.com/tkhquang/KCD2Tools) and
  [DetourModKit](https://github.com/tkhquang/DetourModKit) (MIT;
  read for semantics, no code copied, runtimes never ported).
- Texture codecs: [rusty_dds](https://github.com/Remade-With-Rust/rusty_dds).
  All bundled dependencies: [docs/THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md).

## License

MIT – see [LICENSE](LICENSE). Not affiliated with Warhorse Studios or Deep Silver.
