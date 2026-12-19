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

Version stamping (Cargo.toml version is exact):
[ARCHITECTURE.md](ARCHITECTURE.md#versioning). Update-check opt-outs and
the network surface: [SECURITY.md](SECURITY.md).

## Project layout

```
crates/modforge-core/   everything except the GUI: data model, XML/PAK services,
                        archive install, loadouts, item schema check, conflicts,
                        trash, backups, update check, textures (split-DDS/TIFF),
                        Lua, skin/hiding groups, cfg, audio data
crates/modforge/        egui GUI (pages + editors) + `tex` CLI
docs/                   all documentation (index: docs/README.md)
assets/localization/    UI translations (plain XML)
assets/icons/           app icon (.png/.ico)
assets/fonts/           embedded font subsets (scripts/subset-fonts.py)
scripts/                repository checks
.github/workflows/      CI and releases
```

## Translations

The UI texts live as plain XML in `assets/localization/<Language>.xml` (one `Row` =
key, unused cell, text) and are embedded into the binary at compile time. A missing
key falls back to English at runtime. `python3 scripts/check-localization.py`
(also run by CI) fails on malformed files, duplicate keys, placeholder
mismatches, keys the code uses but `English.xml` does not define, English
keys nothing uses. A language missing a key is a warning, not a
failure: 100% coverage in all 16 locales is the goal, not a gate.

To fix or improve a translation: edit the text cell of the key's
`Row` in that language's XML (keep `{0}`-style placeholders exactly
as in English, keep `Storm` and other proper names untranslated),
run the checker, and open a PR with just that file. To add a new
language: copy `English.xml` to `<Language>.xml`, translate the
text cells, and wire the language into `language.rs` +
`localization.rs` (the checker picks the file up automatically
and warns per missing key while you work).

## CI and releases

`.github/workflows/build.yml` runs on every push and pull request. By default it is
**lint + tests only** — packaging all six platforms for every commit is not realistic.

| Trigger | What runs |
|---|---|
| push / PR (default) | `lint`: rustfmt, clippy `-D warnings`, translation check, `cargo test --workspace`, and a no-default-features compile check; plus MSRV check, core tests + GUI compile check on Windows/macOS. Dependency advisories are non-blocking; license, ban and source policy checks are blocking |
| commit message starts with `[Testing]` | basic lint (no tests — package jobs run them) + `version` + `package` on all 6 platforms (Windows/Linux/macOS × x64/ARM64, tests + binary, zip/tar, macOS as `ModForge.app`) |
| commit message starts with `[Release]` (master only) | basic lint + `version` + `package` + `release`: tag + GitHub release with all 6 packages, `SHA256SUMS.txt`, and the download notes from `docs/release-notes.md` |
| manual `workflow_dispatch` | counts as `[Testing]` |

Draft the changelog part of a release with
`python3 scripts/draft-release-notes.py` (commits since the last
tag, release/bump/merge noise filtered); a human edits it into
`docs/release-notes.md` before releasing — it never publishes.

The tags only match at the very start of the commit message, so mentioning
them mid-message (e.g. in a commit explaining this convention) is safe.
The flip side: old-style messages with the tag at the end (e.g.
`Release retry [Release]`) no longer trigger anything — the tag must be
the first thing in the message.

Releasing: bump `version` in `Cargo.toml`
(`[workspace.package] version`) to the exact release version in the
`[Release]` commit, then `cargo update --workspace` for `Cargo.lock`;
see [ARCHITECTURE.md](ARCHITECTURE.md#versioning).

Scheduled workflows: weekly `cargo audit` + `cargo deny` (audit opens/updates
a tracking issue and fails until advisories are resolved; deny checks
licenses, bans, sources), weekly coverage (fails + tracking issue if core
line coverage drops >1.0 pp vs the previous run; `scripts/coverage-trend.py`),
and a nightly deep-seed fuzz run
(100x iterations, seed logged for reproduction). Linux packages are built on
Ubuntu 22.04 so they run on glibc 2.35+. Nothing needs secrets: the release
uses the workflow's own `GITHUB_TOKEN`. Dependabot proposes GitHub Actions updates monthly and Cargo updates
weekly (archive/TLS crates parse untrusted input).

## After a KCD2 game patch

One command runs steps 1–2 and summarizes vs the expected two flagged
files: `python3 scripts/game-patch-reaudit.py [game/Data dir]`
(`--write-snapshot pre-patch.json` re-baselines after a clean run).
Manual equivalent:

1. Snapshot the new game data and diff against the pre-patch snapshot
   (exit 1 = new parse failures to investigate):

   ```sh
   ModForge --scan-paks --diff pre-patch.json   # compare first
   ModForge --scan-paks --snapshot pre-patch.json  # then re-baseline
   ```

2. Audit for accepted-but-unused data / novel shapes:

   ```sh
   ModForge --scan-paks --audit-unused > audit.txt
   ```

   Expected: only the two vanilla-malformed CommandExecutor files.
3. Widen the known-shape registries (`.adb`/`.mtl`/game-XML/Skald in
   `crates/modforge-core/src/formats.rs`, `adb.rs`, `material.rs`) from
   any new findings, rerun the audit until clean, and add tests.

## Code style

- `rustfmt` formatting, no exceptions (CI checks it); clippy `-D warnings`
  with the *selective* lint list in the root `Cargo.toml` — lints that catch
  real bugs, not pedantic/nursery wholesale. Don't add blanket lint groups;
  argue for a specific lint. Allow a wrong lint locally with a reason
  (`allow_attributes_without_reason` is on).
- No `unwrap()` in non-test code (`clippy::unwrap_used = "deny"`):
  use `expect("why it cannot fail")` with a real reason or context,
  or handle the `None`/`Err` when it is actually reachable. Tests and
  benches may allow it locally.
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
