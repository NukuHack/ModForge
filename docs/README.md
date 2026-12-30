# ModForge docs

One home per fact; other files link here instead of repeating it.

- [GUIDE.md](GUIDE.md) — what every page/feature does, why, how;
  verification status. Canonical feature description.
- [ROADMAP.md](ROADMAP.md) — not implemented yet.
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) — bundled crates and
  licences (generated from `cargo metadata`).
- [release-notes.md](release-notes.md) — download/install text prepended
  to every GitHub release by CI.
- Below in this file: [Development and contributing](#development-and-contributing)
  (build, test, code style, project layout, translations, CI/releases,
  reporting bugs), [Architecture](#architecture) (data flow, job model,
  caches, versioning, how to add a page), and
  [Security and privacy](#security-and-privacy) (supported versions,
  vulnerability reporting, trust model, privacy/network surface).

Root [README.md](../README.md) is the overview; [LICENSE](../LICENSE)
is MIT.

## Development and contributing

Bug reports and pull requests are welcome. This section is the canonical
build/test/CI reference; [Architecture](#architecture) below covers how
the pieces fit together.

### Build from source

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
python3 scripts/extract-lua-api.py Scripts.pak Entities.zip > scripts/lua-api-vanilla.tsv  # vanilla Lua API snapshot
python3 scripts/gen-lua-api.py scripts/lua-api-vanilla.tsv --script-bind ../kcd2-mod-docs/script_bind_2025_01_14 --lua-state ../kcd2-mod-docs/lua_dump_state/LuaState_Sorted.txt  # regenerate the autocomplete table
python3 scripts/test_gen_lua_api.py  # generator parser tests (synthetic fixtures)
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
[Versioning](#versioning). Update-check opt-outs and
the network surface: [Security and privacy](#security-and-privacy).

### Project layout

```
crates/modforge-parse/  format layer: XML/cfg/.adb/.mtl/STORM and other typed
                        parsers, pak/archive containers, textures
                        (split-DDS/TIFF), Lua, skin/hiding groups
crates/modforge-core/   domain/app logic over modforge-parse (re-exported, so
                        `modforge_core::xml` etc. still work): data model,
                        services, merge, loadouts, item schema check,
                        conflicts, trash, backups, update check, audio data
crates/modforge/        egui GUI (pages + editors) + `tex` CLI
docs/                   all documentation (index: docs/README.md)
assets/localization/    UI translations (plain XML)
assets/icons/           app icon (.png/.ico)
assets/fonts/           embedded font subsets (scripts/subset-fonts.py)
scripts/                repository checks
.github/workflows/      CI and releases
```

### Translations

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

### CI and releases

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
see [Versioning](#versioning).

Scheduled workflows: weekly `cargo audit` + `cargo deny` (audit opens/updates
a tracking issue and fails until advisories are resolved; deny checks
licenses, bans, sources), weekly coverage (fails + tracking issue if core
line coverage drops >1.0 pp vs the previous run; `scripts/coverage-trend.py`),
and a nightly deep-seed fuzz run
(100x iterations, seed logged for reproduction). Linux packages are built on
Ubuntu 22.04 so they run on glibc 2.35+. Nothing needs secrets: the release
uses the workflow's own `GITHUB_TOKEN`. Dependabot proposes GitHub Actions updates monthly and Cargo updates
weekly (archive/TLS crates parse untrusted input).

### After a KCD2 game patch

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
   `crates/modforge-parse/src/formats.rs`, `adb.rs`, `material.rs`) from
   any new findings, rerun the audit until clean, and add tests.

### Code style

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
- Enum↔string names come from
  [const_enum](https://github.com/NukuHack/const_enum) (`VariantName`
  derive: `name()`/`NAMES`/`ALL`), nukuhack's own proc-macro, pinned by
  git rev because the name is taken on crates.io; hand-written
  enum→string matches are not re-added. Data-carrying variants and
  formatted messages stay manual.
- Port functionality, don't port bugs. Small feature changes are fine;
  removing functionality is not.
- New logic comes with a test; keep the GUI thin, testable part in
  `modforge-core`, format/container/text code in `modforge-parse`
  (it must not learn app state: no services/merge/UI). Parser/writer
  changes want round-trip tests (parse → write → parse).
- User-facing documentation says what a feature does, why, and a small
  technical note on how, in [GUIDE.md](GUIDE.md) in the same batch.
  Credit sources in the README itself where code or data came from somewhere.
  Ideas not yet implemented go in [ROADMAP.md](ROADMAP.md).

### Reporting bugs

Use the bug report template — ModForge version, OS, KCD2 version, steps to
reproduce, and any log or `--scan-paks` output make a report actionable.
Never attach game files you don't have the rights to share; a small
reproducing mod or the relevant excerpt is enough.

## Architecture

ModForge is a Cargo workspace of three crates:

- **`modforge-parse`** — the format layer: PAK/XML parsing and writing,
  archive containers, typed format parsers (.adb/.mtl/STORM/cfg/…),
  localisation text, Lua/entities, textures, skin/hiding groups, and
  the foundational helpers they share. It knows bytes and files, not
  app state, so UI work rarely rebuilds it.
- **`modforge-core`** — everything else testable without a window: data
  model, mod services (load, export, conflicts, loadouts), merge,
  validation, update check and crash recovery. It re-exports
  `modforge-parse`'s modules, so `modforge_core::xml`/`::pak`/`::adb`
  paths keep working.
- **`modforge`** — the egui GUI (pages + editors) and the headless
  command-line modes (`tex`, `--scan-paks`, `--validate`, `--list-mods`,
  `--conflicts`, `--export-plan`, `--settings`/`--set`) of the same binary.
  The GUI is kept thin: it owns presentation state and calls core.

### Data flow: paks → editors → export

```
game Data/*.pak ─┐
                 ├─ parallel parse (typed registry in data_tables/entries.rs)
Mods/*/Data ─────┘        │
                          ▼
              Forge { base items, mods, localisation, icons }
                          │
              editors mutate in-memory ModItem / text buffers
              (nothing is written until export/apply)
                          ▼
        export: diff vs base game → patch tables + loose files
                → write_pak (deterministic, read-back verified,
                  atomic replace) → rollback copy in Backups/
```

- **Typed registry.** Every table type the game ships has a registry entry
  (`data_tables/entries.rs`, generated from the game's `schema0.xsd` primary keys)
  saying which XML file it lives in and which attribute(s) form its id —
  composite `a+b` keys for join tables. Unknown XML still loads as generic
  items, so new game content degrades gracefully instead of vanishing.
- **Interning.** Attribute names and item paths are interned once
  (`&'static str`); ids and UUIDs stay verbatim `String` because mods abuse
  the standards. Per-keystroke user input is never interned.
- **Scale.** Base-game data is ~73k items. Lists are virtualized, filtering
  and bundles are cached (below), pak parsing is parallel, and batch paths
  avoid O(n²). `--scan-paks` streams entry by entry and reports
  parsed vs could-not-parse per pak without keeping the items.

### Job / worker model

The egui frame callback must never block on IO or heavy compute.

- Long work (boot load, reload, export, archive install/pack, texture
  conversion, conflict scan, update check) runs on a worker thread via
  `spawn_job`, which is **single-flight**: a second job is refused while
  one is running instead of overwriting the busy label.
- Jobs report back over one channel as `JobMsg`s; the frame loop polls it
  each frame and requests repaints while busy, so idle egui still wakes
  when a job finishes.
- Every job body runs inside `run_job_catching` (`catch_unwind`): a panic
  becomes an error toast + log line and clears the busy state instead of
  a silently dead channel. Boot/reload take the only `Forge` with them,
  so their failure path installs a minimal config-only `Forge` — the user
  can fix settings and reload instead of staring at the splash screen.
  (This is why release builds do not use `panic = "abort"`.)
- Inside core, bulk parsing uses scoped threads with per-thread result
  vectors merged after join — no shared mutex slots, no `Arc` payloads.
  The codebase has zero `Rc` and no `Arc` except egui's `Arc<FontData>`.
- Small click-triggered writes stay synchronous on purpose (script
  save, template/.ent writes, conflict report):
  they are kilobytes, the return value drives dirty-flag/reload
  sequencing, and `spawn_job` is single-flight, so queueing them
  would drop or reorder saves. They are still atomic where a crash
  could truncate user data. Anything unbounded or whole-tree
  (archive install, export, trash/restore across devices, conflict
  scan, audio scan, system-font discovery) runs on a worker.
  Debug builds log frames over the 16ms budget to `modforge.log`
  (50ms in release), so new UI-thread blocking shows up in practice.
- Writes that matter are atomic (temp file + rename): paks, manifests,
  config, loadouts. Item navigation history is session-only
  (cleared on close, never persisted). Pak writes are additionally verified by
  reading the temp file back (entry list, sizes, content hashes) before
  the rename, and export keeps rollback copies (newest 5 in `Backups/`).

### Caches and invalidation

Per-frame work must not rescan base-game data. The rule: a cache key
contains everything the cached value depends on, and a **generation**
counter bumps whenever the underlying data reloads or a mod is rescanned,
so stale entries simply never match again (no explicit clearing lists).

- Item list filtering, bundle computation, localisation rows: keyed by
  `(generation, source, search/filter, …)`.
- `ItemDetailCache` / `RelationCache`: the open item's detail view and
  its Related-items walk, keyed by item identity + generation. The
  relation index itself is built once per load, keyed on `u32` indices
  into an owned id table (borrowing pool ids would make the GUI's
  cached index self-referential next to the owning `Forge`).
- `ConfigCache`: parsed cfg document + cvar catalog lookups, keyed by
  content hash so external edits are picked up.
- Icons: decoded lazily, misses cached; **Load all icons** off means
  only the placeholder fallback is kept in RAM.
- Settings disk-usage (Trash/Backups) is computed once and cached,
  refreshed on demand — never a per-frame directory walk.

Editor state is retained across page switches (switching pages discards
nothing, so it doesn't prompt); opening an editor/script/mod/settings
form over a dirty one, and closing the window with unsaved changes, go
through a confirm-discard modal. Dirty editor text is also snapshotted
(throttled) into a recovery slot; the panic hook dumps it to
`recovery-<timestamp>.txt` in the config dir (newest 5 kept, never
auto-applied).

### Network surface

Two optional calls behind the `update-check` feature; canonical
description in [Privacy / network surface](#privacy--network-surface) below.

### Versioning

`Cargo.toml` `[workspace.package] version` **is** the shipped
version, exact. CI's version job reads it as-is and stamps it into
the binary via `MODFORGE_VERSION` at compile time; there is no
auto-increment, so bump it in the `[Release]` commit itself.
Local builds have no stamp and report version `dev` (shown as
`vdev` in the UI, `ModForge dev` for `--version`) and never trigger
update notices.

### How to add a page

Pages are `impl App` methods in `crates/modforge/src/pages/<page>.rs`;
state lives on `App` or in a `*State` struct in `pages/mod.rs`
(the newer pattern, e.g. `ScriptsState`). Checklist:

1. Add the variant to `Page` (`app.rs`) **and** its title key at the
   matching position in `title_key()` — the array is indexed by
   `self as usize`, so inserting a variant mid-enum without updating
   the array silently shifts every later title. Append, or update
   both together. Also add it to the `#[cfg(test)] Page::ALL` list;
   the smoke test then renders it empty and populated.
2. Add the `ui_<page>` key (and any page strings) to
   `assets/localization/English.xml`; other languages fall back to
   English. Run `python3 scripts/check-localization.py`.
3. Create `pages/<page>.rs` with
   `impl App { pub(super) fn <page>_page(&mut self, ui: &mut egui::Ui) }`,
   importing shared widgets/types via `use super::{…}`; declare
   `mod <page>;` in `pages/mod.rs`. Start with
   `header(ui, &self.t("ui_<page>"))` and the `card` / `vscroll_min` /
   `search_field` helpers from `widgets.rs`. ComboBoxes use the
   labeled constructor (`ComboBox::new(id, label)`) and text inputs
   carry a hint — the smoke test's accessibility check enforces
   accessible names on every page.
4. Dispatch it in `page_ui()` (`pages/mod.rs`) — exhaustive match,
   compiler-enforced.
5. Add it to the sidebar list (`app/nav.rs`) if it is a top-level
   page; editor-style pages are reached via `navigate()` / `open_*`
   instead and stay out of the sidebar.
6. State: a `#[derive(Default)] pub struct <Page>State` in
   `pages/mod.rs` held as one `App` field (initialized in
   `App::blank`). If the page can be dirty, wire it into
   `has_unsaved()` / the recovery snapshot and the confirm-discard
   flow, or page switches will treat it inconsistently.
7. Async work goes through `spawn_job` + a new `JobMsg` variant
   (`jobs.rs`) handled in `poll_jobs`; never IO/compute in the frame
   callback. Cache per-frame-expensive work keyed by
   generation/search (see Caches above); virtualize lists with
   `show_rows`.
8. If it has search, give `search_field` an id and add the page to
   the Ctrl+F match in `ui_inner`; if it has a save action, add it
   to `save_current_page` for Ctrl+S.

## Security and privacy

### Supported versions

Only the [latest release](https://github.com/NukuHack/ModForge/releases/latest)
is supported. Security fixes land in a new release rather than as patches to
older versions, so please update before reporting — the issue may already be
fixed.

### Reporting a vulnerability

Please report vulnerabilities privately through GitHub's
[private vulnerability reporting](https://github.com/NukuHack/ModForge/security/advisories/new)
(Security tab → "Report a vulnerability") instead of opening a public issue.
Include the ModForge version, your OS, and steps to reproduce — ideally with
a minimal mod/archive/game file that triggers it, if you can share one safely.

### Trust model

ModForge treats everything it opens as untrusted input: downloaded mod
archives (`.zip`/`.7z`/`.rar`/`.tar`/`.tar.gz`), `.pak` files, game data,
and files inside mod folders (including bookkeeping files a downloaded mod
could have crafted). Archive extraction is guarded against path traversal
(zip-slip) and decompression bombs, and ModForge never executes code from a
mod or archive it installs.

### Privacy / network surface

No telemetry, no accounts, no tracking. Two optional network calls, both
behind the default-on `update-check` cargo feature
(`--no-default-features` removes both and the TLS stack entirely):

1. Update check against the GitHub releases API for this repository —
   notify only, never downloads or installs; turn it off in **Settings**,
   with `enabled=false` in `update-check.properties`, or with
   `MODFORGE_NO_UPDATE_CHECK=1`. The release URL is only trusted if it is
   on this repository.
2. Steam Workshop title lookup for the conflict checker — cached locally,
   so each title is fetched at most once.

Everything else (game folder, mods, settings, log) stays on your machine;
the log file is only ever shared if you attach it to a bug report yourself.
