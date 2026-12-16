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

On first start open **Settings** and select your Kingdom Come: Deliverance II folder
(the one containing `Data`, `Localization` and `Mods`), or use **Detect via Steam**.

## What it does

- **Mods** – create, edit, import, delete (recoverable Trash), export as `.pak`;
  install from `.zip`/`.7z`/`.rar`/`.tar`/`.tar.gz` by button or drag & drop
  (RAR extraction runs in an isolated child process). Export shows a
  "files that will change" preview first.
  Related rows (e.g. Perk + PerkBuff + Buff) copy together as a bundle, with fresh
  non-colliding ids if you want.
- **Items, perks, buffs, localisation (16 languages), STORM rules, Lua scripts** –
  editors with validation against the game's own `item.xsd` and vanilla value ranges,
  undo/redo (buttons + Ctrl+Z) and Ctrl+S save. **Copy Console Command** gives
  you the in-game command to grant an item/perk/buff to Henry for testing.
  Base-game rows load in parallel and stay searchable/filterable at full size.
- **Loadouts** – mod list per save file (`Mods/mod_order.txt`), summed buff preview,
  conflict warning.
- **Conflict checker** – files shipped by more than one mod (Mods folder *and* Steam
  Workshop), whitelist + report. **Merge Paks** resolves duplicate entries git-style.
- **Textures & models** – split DDS (`x.dds`, `x.dds.1…N`, `x.dds.a`) to TIFF/PNG or one
  complete DDS, and back (Texture Importer), normal Z reconstruction/packing,
  gloss merge/separate, icon import, and a Skin / Hiding Groups editor.
  Batch, recursive, drag & drop.
- **Materials** – browse/edit `.mtl` materials from the game paks (attributes,
  textures, PublicParams, sub-materials); Save as… a loose copy for your mod.
- **Audio & config** – play `.ogg`/`.wav`; edit `user.cfg`/`autoexec.cfg`/`mod.cfg`
  preserving comments and binds, with English cvar details, red duplicate/already-present
  highlighting, clear-duplicates, and DumpCommandsVars import. Voiceover `.ogg` files pack
  into the right localisation paks.
- **Safety** – rollback copy of previous `.pak` files on every export (newest 5),
  game mod-id rules enforced, archives cannot write outside the Mods folder.

Page-by-page guide: [docs/GUIDE.md](docs/GUIDE.md). Full list: [docs/FEATURES.md](docs/FEATURES.md). Ideas not yet implemented:
[docs/ROADMAP.md](docs/ROADMAP.md).

## Command line

The same binary is a texture converter CLI:

```sh
ModForge tex convert path/to/Textures -r -o out/   # --png for PNG
ModForge --scan-paks [game-or-Data-dir]  # load every .pak under Data/ (recursive)
                                         # + loose files; per pak: parsed count,
                                         # items extracted, unparseable file names
                                         # filters: --summary --failed-only
                                         # --hide-skipped --grep TEXT --ext EXT
                                         # --limit N (see --scan-paks --help)
ModForge --export-plan <mod-id>          # dry-run: what exporting would write/prune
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

No telemetry, no accounts, no tracking. ModForge makes two optional
network calls: an update check against the GitHub releases API for
this repository (notify only, never downloads or installs; turn it off
in **Settings**, with `enabled=false` in `update-check.properties`, or
with `MODFORGE_NO_UPDATE_CHECK=1`), and a Steam Workshop title lookup
for the conflict checker, cached locally so each title is fetched at
most once. Building from source with `--no-default-features` removes
both (and the TLS stack) entirely.
Everything else (your game folder, mods, settings, log) stays on your
machine; the log file in the config folder below is only ever shared
if you attach it to a bug report yourself.

## Where ModForge keeps its files

Windows `%APPDATA%\ModForge` · macOS `~/Library/Application Support/ModForge` ·
Linux `~/.config/modforge` (or `$XDG_CONFIG_HOME/modforge`) — settings, loadouts,
whitelist, `Trash/` and `Backups/`.

## Build from source

Rust 1.95+ (plus a C/C++ compiler for the bundled UnRAR sources; Linux also needs the
GUI dev libraries listed in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)):

```sh
git clone https://github.com/NukuHack/ModForge.git && cd ModForge
cargo test --workspace
cargo run --release -p modforge
```

Contributing, project layout, translations and how CI/releases work:
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). How the pieces fit together:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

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
  All bundled dependencies: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

MIT – see [LICENSE](LICENSE). Not affiliated with Warhorse Studios or Deep Silver.
