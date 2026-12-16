# Architecture

ModForge is a Cargo workspace of two crates:

- **`modforge-core`** — everything testable without a window: data model,
  PAK/XML parsing and writing, archive install, mod services (load, export,
  conflicts, loadouts), localisation, Lua/entities, STORM, cfg, textures,
  skin/hiding groups, update check, logging and crash recovery.
- **`modforge`** — the egui GUI (pages + editors) and the `tex` /
  `--scan-paks` / `--settings` command-line modes of the same binary.
  The GUI is kept thin: it owns presentation state and calls core.

## Data flow: paks → editors → export

```
game Data/*.pak ─┐
                 ├─ parallel parse (typed registry in data_tables.rs)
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
  (`data_tables.rs`, generated from the game's `schema0.xsd` primary keys)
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

## Job / worker model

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
  save, template/.ent writes, conflict report, item-history append):
  they are kilobytes, the return value drives dirty-flag/reload
  sequencing, and `spawn_job` is single-flight, so queueing them
  would drop or reorder saves. They are still atomic where a crash
  could truncate user data. Anything unbounded or whole-tree
  (archive install, export, trash/restore across devices, conflict
  scan, audio scan, system-font discovery) runs on a worker.
  Debug builds log frames over the 16ms budget to `modforge.log`
  (50ms in release), so new UI-thread blocking shows up in practice.
- Writes that matter are atomic (temp file + rename): paks, manifests,
  config, loadouts, history. Pak writes are additionally verified by
  reading the temp file back (entry list, sizes, content hashes) before
  the rename, and export keeps rollback copies (newest 5 in `Backups/`).

## Caches and invalidation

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

## Network surface

Two optional network calls, both behind the default-on `update-check`
cargo feature (`--no-default-features` links no TLS stack at all):

1. GitHub releases API update check — notify only, once per version,
   opt-out in Settings / `update-check.properties` /
   `MODFORGE_NO_UPDATE_CHECK=1`. The release URL is only trusted if it
   is on this repository.
2. Steam Workshop title lookup for the conflict checker — cached in the
   config dir, so each title is fetched at most once.

No telemetry, no accounts. Everything else stays on the user's machine;
`modforge.log` (config dir) is only shared if the user attaches it.

## Versioning

`Cargo.toml` `[workspace.package] version` is **not** the shipped
version: its `MAJOR.MINOR` is the release line and its patch is a floor.
CI's version job picks `max(Cargo patch, last tag patch + 1)` and stamps
it into the binary via `MODFORGE_VERSION` at compile time. Local builds
have no stamp and report version `dev` (shown as `vdev` in the UI,
`ModForge dev` for `--version`) and never trigger update notices. So a
stale-looking Cargo version (e.g. `0.6.4` while releases are at 0.6.7)
is expected — bump it only to start a new minor line or skip a patch.

## How to add a page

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
