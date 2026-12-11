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

### 1. Prerequisites

| Tool | Version | Notes |
|---|---|---|
| JDK | 21 or newer | e.g. [Temurin](https://adoptium.net). `java -version` and `javac -version` must both work. |
| Maven | 3.9+ | `mvn -v` must show the same JDK. |
| Rust | 1.85+ | install with [rustup](https://rustup.rs). Only needed for the native texture library. |
| C linker | – | **Windows:** "Build Tools for Visual Studio" (C++ workload) · **Linux:** `build-essential` (gcc) · **macOS:** `xcode-select --install` |

No C/C++ libraries are needed; the texture codecs are pure Rust.

### 2. Build and test

```sh
git clone https://github.com/NukuHack/ModForge.git && cd ModForge

# native texture library + command line tool (≈1 min the first time)
cd native
cargo test --release
cargo build --release          # → target/release/libmodforge_tex.so | modforge_tex.dll | libmodforge_tex.dylib
cd ..

# Java app: compile, run all tests, build target/mod-forge-dev.jar
mvn -Dmodforge.tex.lib=$PWD/native/target/release/libmodforge_tex.so verify
```

`modforge.tex.lib` points the app at the library you just built (use the `.dll` / `.dylib` file on Windows / macOS;
a relative path works too). Without it the app looks for a library bundled inside the jar, see *Packaging*.

### 3. Run

```sh
java -Dmodforge.tex.lib=$PWD/native/target/release/libmodforge_tex.so -jar target/mod-forge-dev.jar
```

In IntelliJ / Eclipse: enable annotation processing (Lombok), run `com.nukuhack.modforge.Main` and add the VM option
`-Dmodforge.tex.lib=<path to the library>`.

### 4. Useful commands

```sh
mvn -Dmodforge.tex.lib=... -Dtest=ArchiveInstallerTest test      # one test class
cargo test --release batch                                       # native tests whose name contains "batch"
python3 scripts/check-localization.py                            # translation files
cargo fmt && cargo clippy --release --all-targets -- -D warnings # what CI enforces on the Rust code
```

### 5. Packaging

*Jar that bundles the native libraries* – put one library per platform in `native/dist/<os>-<arch>/` before
`mvn package` (`linux-x86_64/libmodforge_tex.so`, `linux-aarch64/…`, `windows-x86_64/modforge_tex.dll`,
`windows-aarch64/…`, `macos-x86_64/libmodforge_tex.dylib`, `macos-aarch64/…`). The app extracts the matching one on start.

*App with its own Java runtime* (what the releases contain) – after `mvn package` with your platform's library in
`native/dist`:

```sh
mkdir -p build/input && cp target/mod-forge-*.jar build/input/modforge.jar
jpackage --type app-image --name ModForge --input build/input --main-jar modforge.jar \
  --main-class com.nukuhack.modforge.Main --add-modules java.desktop,java.logging,java.xml,java.prefs,java.net.http,jdk.crypto.ec,jdk.unsupported \
  --java-options --enable-native-access=ALL-UNNAMED --dest build/dist
```

### 6. Troubleshooting

| Symptom | Fix |
|---|---|
| `Cannot load native texture library` / `No bundled native texture library for …` | Build `native/` first and pass `-Dmodforge.tex.lib=<file>`; the file must match your OS **and** CPU architecture. |
| `UnsatisfiedLinkError … wrong ELF class / not a valid Win32 application` | Library built for another architecture (e.g. x64 library on an ARM JVM). Rebuild on the machine you run on. |
| `error: linker 'cc' not found` / `link.exe not found` | Install the C linker from the prerequisites table. |
| `package lombok… does not exist` in an IDE | Enable annotation processing and install the Lombok plugin. |
| `Tables.pak not found` | The game folder in *Settings* is wrong; it must contain `Data/Tables.pak`. |

### 7. Translations

The UI texts live as plain XML in `src/main/localization/<Language>.xml` (one `Row` = key, unused cell, text).
Maven zips them into `local.zip` at build time, so the repository contains no binary. A missing key falls back to
English. `python3 scripts/check-localization.py` (also run by CI) fails on malformed files, duplicate keys and keys
that the code uses but `English.xml` does not define.

### 8. Project layout

```
src/main/java/com/nukuhack/
  modforge/backend/        data model, XML/PAK services, and the testable logic in backend/mods
                           (archive install, loadouts, item schema check, conflicts, trash, backups) and backend/update
  modforge/frontend/       Swing pages – keep them thin, put logic in backend/
  image/                   texture API used by the UI (talks to the native library through NativeTex)
src/main/localization/     UI translations (plain XML)
native/                    Rust crate: split-DDS loader, TIFF export, JNI bindings, modforge-tex CLI
scripts/                   repository checks
.github/workflows/         CI and releases
```

## Technical overview: CI and releases

`.github/workflows/build.yml` runs on every push and pull request:

```
lint ─┐                                    rustfmt, clippy -D warnings, translation check
      ├─► package ×6 ─► universal ─► release
version ┘   (tests + app)   (one jar)   (main branch only)
```

| Job | What it does |
|---|---|
| `lint` | `cargo fmt --check`, `cargo clippy -D warnings`, `scripts/check-localization.py` |
| `version` | Reads `VERSION` (`MAJOR.MINOR`, edit it by hand for a new minor) and picks the next free `v<MAJOR.MINOR>.<n>` tag |
| `package` | On each of Windows x64/ARM64, Linux x64/ARM64, macOS Intel/Apple Silicon: `cargo test` + build the native library, `mvn verify` (all Java tests), build the self-contained app with `jpackage`, zip/tar it together with the `modforge-tex` tool |
| `universal` | Collects the six native libraries and builds one jar that runs everywhere (Java 21+) |
| `release` | Only on pushes to `main`: creates the tag and the GitHub release with all 13 files and `SHA256SUMS.txt` |

- **Every push to `main` is a release.** Keep `main` green; put `[skip release]` in a commit message for docs-only changes.
- Pull requests run everything except `release`.
- The release version is stamped into the jar (`Implementation-Version`, used by the update notice) through
  `mvn -Drevision=<version>`; local builds are `dev`, which never nags about updates.
- Nothing needs secrets: the release uses the workflow's own `GITHUB_TOKEN`.
- To reproduce a CI leg locally run the commands from *Build and test*; to add a platform add a line to the
  `package` matrix (and to the file-count check in `release`).
- Dependabot proposes updates for GitHub Actions, Cargo and Maven once a month.

## Contributing

1. Make the change; new logic comes with a test (Rust: `native/tests`, Java: `src/test`). Keep Swing code thin and put
   the testable part in `backend/`.
2. Run what CI runs: `cargo fmt --check && cargo clippy --release --all-targets -- -D warnings && cargo test --release`
   in `native/`, `python3 scripts/check-localization.py`, and `mvn -Dmodforge.tex.lib=<library> verify`.
3. Open a pull request. Ideas that are not implemented yet are in [docs/ROADMAP.md](docs/ROADMAP.md).

## Credits

ModForge builds on ideas from the community tools
[Destuur/ModForge](https://github.com/Destuur/ModForge),
[Kamzik123/KCDTextureExporter](https://github.com/Kamzik123/KCDTextureExporter),
[realpawski/KCD2-ModMaster](https://github.com/realpawski/KCD2-ModMaster) and
[maximusmaltby/KCD2MCC](https://github.com/maximusmaltby/KCD2MCC). Texture codecs: [rusty_dds](https://github.com/Remade-With-Rust/rusty_dds).
See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

MIT – see [LICENSE](LICENSE). Not affiliated with Warhorse Studios or Deep Silver.
