# Development and contributing

Bug reports and pull requests are welcome. This file is the canonical
build/test/CI reference; [ARCHITECTURE.md](ARCHITECTURE.md) covers how
the pieces fit together.

## Build from source

| Tool | Version | Notes |
|---|---|---|
| Rust | 1.95+ | install with [rustup](https://rustup.rs) |
| C/C++ compiler | – | **Windows:** "Build Tools for Visual Studio" (C++ workload) · **Linux:** `build-essential` · **macOS:** `xcode-select --install`. Needed for the bundled UnRAR sources. |
| Linux GUI libs | – | `libgl1-mesa-dev libegl1-mesa-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libasound2-dev` (build time only) |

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
cargo check --workspace --all-targets --no-default-features
python3 scripts/check-localization.py  # translation files
python3 scripts/extract-lua-api.py Scripts.pak Entities.zip > api.tsv  # Lua API from game data
python3 scripts/gen-lua-api.py api.tsv  # regenerate the autocomplete table
cargo run --release -p modforge-core --example perf   # synthetic scale benchmark
./target/release/ModForge --version
```

Repository maintenance scripts:

```sh
python3 scripts/gen-table-entries.py Tables.pak > entries.rs
python3 scripts/gen-sbom.py modforge-sbom.cdx.json
python3 scripts/subset-fonts.py
```

`gen-table-entries.py` derives the generated typed-table registry block from
the retail `Tables.pak`; `gen-sbom.py` writes a CycloneDX SBOM from the locked
Cargo dependency graph; `subset-fonts.py` rebuilds the embedded fallback fonts
from system fonts and requires the Python `fontTools` package.

Local builds report version `dev` (shown as `vdev` in the UI) and never nag about
updates. Release builds get the version stamped in by CI through the
`MODFORGE_VERSION` environment variable at compile time. The `version` in
`Cargo.toml` is only the release line plus a patch *floor* (see
[ARCHITECTURE.md](ARCHITECTURE.md#versioning)), so it normally lags the latest
release — that is expected, not drift. The update check can be turned off in
Settings, with `enabled=false` in `update-check.properties` (in the config
folder), or with `MODFORGE_NO_UPDATE_CHECK=1`; building with
`--no-default-features` removes it (and workshop-title fetching) entirely.

## Project layout

```
crates/modforge-core/   everything except the GUI: data model, XML/PAK services,
                        archive install, loadouts, item schema check, conflicts,
                        trash, backups, update check, textures (split-DDS/TIFF),
                        Lua, skin/hiding groups, cfg, audio data
crates/modforge/        egui GUI (pages + editors) + `tex` CLI
docs/                   GUIDE (features), ARCHITECTURE, ROADMAP,
                        SECURITY, THIRD_PARTY_NOTICES, release-notes
assets/localization/    UI translations (plain XML)
assets/icons/           app icon (.png/.ico)
assets/fonts/           embedded font subsets (scripts/subset-fonts.py)
scripts/                repository checks
.github/workflows/      CI and releases
docs/release-notes.md   download/install text prepended to every release
```

## Translations

The UI texts live as plain XML in `assets/localization/<Language>.xml` (one `Row` =
key, unused cell, text) and are embedded into the binary at compile time. A missing
key falls back to English. `python3 scripts/check-localization.py` (also run by CI)
fails on malformed files, duplicate keys and keys that the code uses but
`English.xml` does not define.

## CI and releases

`.github/workflows/build.yml` runs on every push and pull request. By default it is
**lint + tests only** — packaging all six platforms for every commit is not realistic.

| Trigger | What runs |
|---|---|
| push / PR (default) | `lint`: rustfmt, clippy `-D warnings`, translation check, `cargo test --workspace`, and a no-default-features compile check; plus MSRV check, core tests + GUI compile check on Windows/macOS. Dependency advisories are non-blocking; license, ban and source policy checks are blocking |
| commit message starts with `[Testing]` | basic lint (no tests — package jobs run them) + `version` + `package` on all 6 platforms (Windows/Linux/macOS × x64/ARM64, tests + binary, zip/tar, macOS as `ModForge.app`) |
| commit message starts with `[Release]` (master only) | basic lint + `version` + `package` + `release`: tag + GitHub release with all 6 packages, `SHA256SUMS.txt`, and the download notes from `docs/release-notes.md` |
| manual `workflow_dispatch` | counts as `[Testing]` |

The tags only match at the very start of the commit message, so mentioning
them mid-message (e.g. in a commit explaining this convention) is safe.
The flip side: old-style messages with the tag at the end (e.g.
`Release retry [Release]`) no longer trigger anything — the tag must be
the first thing in the message.

The version job reads `MAJOR.MINOR` from `Cargo.toml` (`[workspace.package] version`;
bump it there for a new minor, and update `Cargo.lock` with `cargo update --workspace`)
and picks `max(Cargo patch, last tag patch + 1)` as the next `v<MAJOR.MINOR>.<n>` tag,
so bumping the Cargo patch deliberately skips a number. Weekly workflows run `cargo audit` and `cargo deny`. The audit run opens or
updates a tracking issue for advisories and fails the scheduled run until they
are resolved; the deny run checks licenses, bans and sources, and a deep-seed
fuzz run performs 100x iterations with the random seed logged. Linux packages are built on
Ubuntu 22.04 so they run on glibc 2.35+. Nothing needs secrets: the release uses the
workflow's own `GITHUB_TOKEN`. Dependabot proposes updates for GitHub Actions and
Cargo once a month.

## Code style

- `rustfmt` formatting, no exceptions (CI checks it); clippy `-D warnings`
  with the *selective* lint list in the root `Cargo.toml` — lints that catch
  real bugs, not pedantic/nursery wholesale. Don't add blanket lint groups;
  argue for a specific lint. Allow a wrong lint locally with a reason
  (`allow_attributes_without_reason` is on).
- Type-driven design: impossible states unrepresentable (enums over bool
  clusters / magic strings / empty-string sentinels), plain references and
  lifetimes over `Rc`/`Arc` where ownership allows, no clones that don't
  earn their keep — base-game scale means per-frame/per-row allocations matter.
- Port functionality, don't port bugs. Small feature changes are fine;
  removing functionality is not.
- New logic comes with a test; keep the GUI thin, testable part in
  `modforge-core`. Parser/writer changes want round-trip tests
  (parse → write → parse).
- User-facing documentation says what a feature does, why, and a small
  technical note on how, in [GUIDE.md](GUIDE.md) in the same batch.
  Credit sources in the README itself where code or data came from somewhere.
  Ideas not yet implemented go in [ROADMAP.md](ROADMAP.md).

## Reporting bugs

Use the bug report template — ModForge version, OS, KCD2 version, steps to
reproduce, and any log or `--scan-paks` output make a report actionable.
Never attach game files you don't have the rights to share; a small
reproducing mod or the relevant excerpt is enough.
