# ModForge

[![build](https://github.com/NukuHack/ModForge/actions/workflows/build.yml/badge.svg)](https://github.com/NukuHack/ModForge/actions/workflows/build.yml)
[![latest release](https://img.shields.io/github/v/release/NukuHack/ModForge)](https://github.com/NukuHack/ModForge/releases/latest)

A desktop toolkit for **Kingdom Come: Deliverance II** modders: edit game data and localisation, build mods into
ready-to-use `.pak` files, manage load order, find mod conflicts, and convert the game's textures.
Runs on Windows, Linux and macOS (x64 and ARM).

## Download

Every push to `main` publishes a release with ready-to-run packages. **No Java needed** – the runtime is bundled.
Get the one for your system from the [latest release](https://github.com/NukuHack/ModForge/releases/latest):

| System | Package |
|---|---|
| Windows 10/11 (Intel/AMD) | `ModForge-<version>-windows-x64.zip` |
| Windows 11 on ARM | `ModForge-<version>-windows-arm64.zip` |
| Linux (x86-64) | `ModForge-<version>-linux-x64.tar.gz` |
| Linux (ARM64) | `ModForge-<version>-linux-arm64.tar.gz` |
| macOS (Apple Silicon) | `ModForge-<version>-macos-arm64.zip` |
| macOS (Intel) | `ModForge-<version>-macos-x64.zip` |
| Any (needs Java 21+) | `ModForge-<version>-universal.jar` – run with `java -jar` |

Unzip anywhere and start `ModForge` (`ModForge.exe` on Windows, `bin/ModForge` on Linux, `ModForge.app` on macOS).

> The packages are not code-signed, so the first start may show a warning.
> **Windows:** *More info → Run anyway*. **macOS:** right-click → *Open*, or run
> `xattr -dr com.apple.quarantine ModForge.app`.

On first start open **Settings** and select your Kingdom Come: Deliverance II folder (the one that contains `Data`,
`Localization` and `Mods`). ModForge tells you if the folder is not valid.

## What it does

- **Mods** – create, edit, import and delete mods (deleted mods go to a recoverable Trash folder), export as `.pak`;
  install from `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz` by button or drag & drop.
- **Items, perks, buffs, localisation (16 languages), STORM rules** – generic editors; items are checked against the
  game's own `item.xsd` (with vanilla value ranges) before export. Items can be added to Henry's starting inventory.
- **Loadouts** – a mod list per save file, written to `Mods/mod_order.txt`, with a summed buff preview and a warning
  for mod ids the game would ignore.
- **Conflict checker** – finds files that more than one mod ships (Mods folder *and* Steam Workshop), with a whitelist
  and a text report.
- **Texture converter** – the game's split DDS files (`x.dds`, `x.dds.1…N`, alpha `x.dds.a`) to TIFF or one complete
  DDS; normal-map Z reconstruction; gloss merge or separate. Batch, recursive, drag & drop, remembers your settings.
- **Safety** – a rollback copy of the previous `.pak` files is kept on every export (newest 5), the mod-id rule of the
  game is enforced, archives cannot write outside the Mods folder.
- **Updates** – tells you (once per version) when a newer release exists. Turn it off with `enabled=false` in
  `update-check.properties` (see below) or start with `-Dmodforge.noupdatecheck=true`.

The full list with what is covered by automated tests is in [docs/FEATURES.md](docs/FEATURES.md).

## Texture converter on the command line

Each release also contains `modforge-tex` (no GUI, no Java) for scripts and batch jobs:

```sh
modforge-tex convert path/to/Textures -r -o out/         # whole tree, keeps the folder layout
modforge-tex convert rock_dif.dds -o rock.tif --raw --gloss
modforge-tex info rock_dif.dds
```

## Where ModForge keeps its files

| System | Folder |
|---|---|
| Windows | `%APPDATA%\ModForge` |
| macOS | `~/Library/Application Support/ModForge` |
| Linux | `~/.config/modforge` (or `$XDG_CONFIG_HOME/modforge`) |

It holds your settings, loadouts, the conflict-checker whitelist, `Trash/` (deleted mods) and `Backups/`
(pre-export copies). Delete `Trash/` or `Backups/` any time to free space.

## Build from source

Needs JDK 21+, Maven and Rust ≥ 1.85.

```sh
cd native && cargo test --release && cargo build --release && cd ..
mvn -Dmodforge.tex.lib=$PWD/native/target/release/libmodforge_tex.so verify   # .dll / .dylib on Windows / macOS
java -Dmodforge.tex.lib=$PWD/native/target/release/libmodforge_tex.so -jar target/mod-forge-*.jar
```

To bundle libraries into the jar, put them in `native/dist/<os>-<arch>/` (`linux-x86_64/libmodforge_tex.so`,
`windows-x86_64/modforge_tex.dll`, `macos-aarch64/libmodforge_tex.dylib`, …) before `mvn package`; CI does this for
all six targets and also builds the packages with `jpackage`.

### Architecture

```
Java 21 / Swing UI + XML/PAK logic      src/main/java
        │  JNI (byte[] / String only)
        ▼
native/  modforge-tex  (Rust)           KCD split-DDS loader, TIFF export, CLI, JNI glue
        │
        ▼
rusty_dds (pure Rust, MIT)              all BCn decode / encode
```

The native library has no C/C++ dependencies. Errors – including Rust panics – become Java `IOException`s; bad
input can not crash the JVM.

### Releases

A push to `main` runs the tests on all six platforms, then tags `v<pom version>.<n>` (for example `v0.5.3`),
and attaches every package to a new GitHub release. Put `[skip release]` in a commit message to skip publishing.

## Credits

ModForge builds on ideas from the community tools
[Destuur/ModForge](https://github.com/Destuur/ModForge),
[Kamzik123/KCDTextureExporter](https://github.com/Kamzik123/KCDTextureExporter),
[realpawski/KCD2-ModMaster](https://github.com/realpawski/KCD2-ModMaster) and
[maximusmaltby/KCD2MCC](https://github.com/maximusmaltby/KCD2MCC). Texture codecs: [rusty_dds](https://github.com/Remade-With-Rust/rusty_dds).
See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

MIT – see [LICENSE](LICENSE). Not affiliated with Warhorse Studios or Deep Silver.
