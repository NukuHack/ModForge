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
edit/clone any pak file, DDS preview, audio player), and a
comment-preserving config editor.

Page-by-page guide and verification status: [docs/GUIDE.md](docs/GUIDE.md).
Ideas not yet implemented: [docs/ROADMAP.md](docs/ROADMAP.md).
All docs: [docs/](docs/README.md).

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
ModForge --export-plan <mod-id>          # dry-run: what exporting would write/prune
ModForge --list-mods [--json]            # mods in the configured game dir
ModForge --conflicts [--json]            # files shipped by >1 mod (exit 1 if any)
ModForge --validate <mod-folder> [--json]  # manifest + PTF/table checks (exit 1 on errors)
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

## Privacy

No telemetry, no accounts, no tracking; two optional network calls
(update check, Steam Workshop titles), both removable. Details:
[docs/README.md](docs/README.md#security-and-privacy).

## Where ModForge keeps its files

Windows `%APPDATA%\ModForge` · macOS `~/Library/Application Support/ModForge` ·
Linux `~/.config/modforge` (or `$XDG_CONFIG_HOME/modforge`) — settings, loadouts,
whitelist, `Trash/` and `Backups/`.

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
  [maximusmaltby/KCD2MCC](https://github.com/maximusmaltby/KCD2MCC).
- Cvar semantics follow the official
  [CryEngine console/config documentation](https://www.cryengine.com/docs/static/engines/cryengine-3/categories/1638401/pages/1605736);
  bundled English cvar notes keep per-row cleanup.cfg/community-guide sources.
- The official [Warhorse modding documentation](https://warhorse.youtrack.cloud/articles/KM-A-1)
  — thanks to the Warhorse developers for documenting the mod format, and to the
  KCD/KCD2 modding community for everything learned by taking the game apart.
- Texture codecs: [rusty_dds](https://github.com/Remade-With-Rust/rusty_dds).
  All bundled dependencies: [docs/THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md).

## License

MIT – see [LICENSE](LICENSE). Not affiliated with Warhorse Studios or Deep Silver.
