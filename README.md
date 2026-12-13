# ModForge

[![build](https://github.com/NukuHack/ModForge/actions/workflows/build.yml/badge.svg)](https://github.com/NukuHack/ModForge/actions/workflows/build.yml)
[![latest release](https://img.shields.io/github/v/release/NukuHack/ModForge)](https://github.com/NukuHack/ModForge/releases/latest)

A desktop toolkit for **Kingdom Come: Deliverance II** modders: edit game data and localisation, build mods into
ready-to-use `.pak` files, manage load order, find mod conflicts, and convert the game's textures.
Runs on Windows, Linux and macOS (x64 and ARM).

## Download

Every push to `master` publishes a release with ready-to-run native packages. **No Java, no runtime to install** – ModForge is a single native binary per platform (pure Rust).
Get the one for your system from the [latest release](https://github.com/NukuHack/ModForge/releases/latest):

| System | Package |
|---|---|
| Windows 10/11 (Intel/AMD) | `ModForge-<version>-windows-x64.zip` |
| Windows 11 on ARM | `ModForge-<version>-windows-arm64.zip` |
| Linux (x86-64) | `ModForge-<version>-linux-x64.tar.gz` |
| Linux (ARM64) | `ModForge-<version>-linux-arm64.tar.gz` |
| macOS (Apple Silicon) | `ModForge-<version>-macos-arm64.zip` |
| macOS (Intel) | `ModForge-<version>-macos-x64.zip` |

Unzip anywhere and start `ModForge` (`ModForge.exe` on Windows, `./ModForge` on Linux, `ModForge.app` on macOS). The texture converter CLI is built into the same binary (`ModForge tex …`).

**Linux requirement: glibc 2.35 or newer** (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch, …).
Check yours with `ldd --version`. If you get ``version `GLIBC_x.xx' not found``, your distro is
older than that — do **not** try to install a newer glibc by hand (it is the core system library;
replacing it breaks the system). Either upgrade the distro, or build from source (below), which
links against your own glibc.

> The packages are not code-signed, so the first start may show a warning.
> **Windows:** *More info → Run anyway*. **macOS:** right-click → *Open*, or run
> `xattr -dr com.apple.quarantine ModForge.app`.

On first start open **Settings** and select your Kingdom Come: Deliverance II folder (the one that contains `Data`,
`Localization` and `Mods`) — or use **Detect via Steam**. ModForge tells you if the folder is not valid.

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
  `update-check.properties` (see below) or start with `MODFORGE_NO_UPDATE_CHECK=1`.

The full list with what is covered by automated tests is in [docs/FEATURES.md](docs/FEATURES.md).

## Texture converter on the command line

The same binary doubles as a texture converter CLI for scripts and batch jobs:

```sh
ModForge tex convert path/to/Textures -r -o out/         # whole tree, keeps the folder layout
ModForge tex convert rock_dif.dds -o rock.tif --raw --gloss
ModForge tex info rock_dif.dds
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

ModForge is a Rust workspace; there is no Java/Maven/JNI anymore.

| Tool | Version | Notes |
|---|---|---|
| Rust | 1.85+ | install with [rustup](https://rustup.rs) |
| C/C++ compiler | – | **Windows:** "Build Tools for Visual Studio" (C++ workload) · **Linux:** `build-essential` · **macOS:** `xcode-select --install`. Needed for the bundled UnRAR sources. |
| Linux GUI libs | – | `libgl1-mesa-dev libegl1-mesa-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev` (build time only) |

```sh
git clone https://github.com/NukuHack/ModForge.git && cd ModForge
cargo test --workspace                 # all tests
cargo run --release -p modforge        # the GUI (binary name: ModForge)
cargo run --release -p modforge -- tex --help
cargo build --workspace --release      # → target/release/ModForge (GUI + `tex` CLI)
```

Useful commands:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/check-localization.py  # translation files
./target/release/ModForge --version
```

Local builds report version `dev` and never nag about updates. Release builds get the version stamped in by CI through the `MODFORGE_VERSION` environment variable at compile time.

### Translations

The UI texts live as plain XML in `assets/localization/<Language>.xml` (one `Row` = key, unused cell, text) and are embedded into the binary at compile time. A missing key falls back to English. `python3 scripts/check-localization.py` (also run by CI) fails on malformed files, duplicate keys and keys that the code uses but `English.xml` does not define.

### Project layout

```
crates/modforge-core/   everything except the GUI: data model, XML/PAK services,
                        archive install, loadouts, item schema check, conflicts,
                        trash, backups, update check, textures (split-DDS/TIFF)
crates/modforge/        egui GUI (pages + editors) + `tex` CLI
assets/localization/    UI translations (plain XML)
assets/icons/           app icon (.png/.ico)
scripts/                repository checks
.github/workflows/      CI and releases
```

## Technical overview: CI and releases

`.github/workflows/build.yml` runs on every push and pull request:

```
lint ─┐                                    rustfmt, clippy -D warnings, translation check
      ├─► package ×6 ─► release
version ┘   (tests + app)   (main branch only)
```

| Job | What it does |
|---|---|
| `lint` | `cargo fmt --check`, `cargo clippy -D warnings`, `scripts/check-localization.py` |
| `version` | Reads `MAJOR.MINOR` from `Cargo.toml` (`[workspace.package] version`; bump it there for a new minor) and picks the next free `v<MAJOR.MINOR>.<n>` tag |
| `package` | On each of Windows x64/ARM64, Linux x64/ARM64, macOS Intel/Apple Silicon: `cargo test --workspace --release`, build the single binary, zip/tar it (macOS as `ModForge.app`) |
| `release` | Only on pushes to `master`: creates the tag and the GitHub release with all 6 platform packages and `SHA256SUMS.txt` |

- **Every push to `master` is a release.** Keep `master` green; put `[skip release]` in a commit message for docs-only changes.
- Pull requests run everything except `release`.
- The release version is stamped into the binaries through `MODFORGE_VERSION` at compile time; local builds are `dev`, which never nags about updates.
- Nothing needs secrets: the release uses the workflow's own `GITHUB_TOKEN`.
- Dependabot proposes updates for GitHub Actions and Cargo once a month.

## Contributing

1. Make the change; new logic comes with a test. Keep the GUI thin and put the testable part in `modforge-core`.
2. Run what CI runs: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, and `python3 scripts/check-localization.py`.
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

CI: pushes run lint and tests. Add the Testing tag to a commit message to package all six platforms, or the Release tag to also publish a release.
