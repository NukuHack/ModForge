# Contributing to ModForge

ModForge is a Rust desktop toolkit for Kingdom Come: Deliverance II modders
(egui GUI + `tex` CLI). Bug reports and pull requests are welcome.

## Build and test

You need Rust 1.85+ (via [rustup](https://rustup.rs)) and a C/C++ compiler
(Windows: Visual Studio Build Tools C++ workload; Linux: `build-essential`
plus the GUI dev libraries; macOS: `xcode-select --install`). Full details,
including the Linux package list, are in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

```sh
cargo test --workspace                        # all tests
cargo run -p modforge                         # the GUI
cargo fmt --all -- --check                    # formatting
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/check-localization.py         # translation files
```

Please make sure fmt, clippy, the localization check and the tests pass
before opening a pull request — CI runs exactly those.

## Commit messages and CI

CI (`.github/workflows/build.yml`) decides what to build from the commit
message:

| Commit message | What CI does |
|---|---|
| plain (default) | lint + tests only |
| starts with `[Testing]` | also packages all 6 platforms (Windows/Linux/macOS × x64/ARM64) |
| starts with `[Release]` (master only) | packages + publishes a GitHub release |

"> The bracketed tags only match at the very start of the commit message,
> so mentioning them mid-message is safe. Start a message with one only
> when you actually want that run. Note the flip side: old-style messages
> with the tag at the end (e.g. `Release retry [Release]`) no longer
> trigger anything — the tag must be the first thing in the message.

## Code style

- `rustfmt` formatting, no exceptions (CI checks it).
- Clippy with `-D warnings`. The workspace enables a *selective* lint list
  in the root `Cargo.toml` — lints that catch real bugs, not pedantic/nursery
  wholesale. Please don't add blanket lint groups; if you want a new lint,
  argue for that specific one. If a lint is wrong for a spot, allow it locally
  with a reason (`allow_attributes_without_reason` is on).
- Type-driven design: make impossible states unrepresentable (enums over
  bool clusters / magic strings / empty-string sentinels), plain references
  and lifetimes over `Rc`/`Arc` where ownership allows, and avoid clones
  that don't earn their keep — this code runs at base-game scale
  (tens of thousands of rows), so per-frame and per-row allocations matter.
- Port functionality, don't port bugs. Small feature changes are fine;
  removing functionality is not.
- Add or update tests for parser/writer changes; round-trip tests
  (parse → write → parse) are especially valuable here.

## Where things live

```
crates/modforge-core/   everything except the GUI: data model, XML/PAK,
                        archive install, conflicts, loadouts, textures,
                        Lua, cfg, localization
crates/modforge/        egui GUI (pages + editors) and the `tex` CLI
assets/                 localization XML, icons, embedded fonts, cfg catalog
scripts/                repository checks and generators
docs/GUIDE.md           user guide
docs/FEATURES.md        feature list
docs/ROADMAP.md         planned work and known limitations
docs/DEVELOPMENT.md     build setup, project layout, CI/release details
```

User-facing documentation should say what a feature does, why, and add a
small technical note on how. Credit sources in the README itself where code
or data came from somewhere.

## Reporting bugs

Use the bug report template — ModForge version, OS, KCD2 version, steps to
reproduce, and any log or `--scan-paks` output make a report actionable.
Never attach game files you don't have the rights to share; a small
reproducing mod or the relevant excerpt is enough.
