# TODO

New or remaining TODOs from an audit saved on 2026-12-16. File and line
references are as noted at that time (around `730e5b5` on `master`); verify
them before acting, as they will drift.

## Bugs and nits

- [x] `archive.rs` ~line 159: the disk-space error message has about 17
  literal spaces inside the string ("...extract this archive: next entry
  needs..."). It looks like a `\` line continuation was lost. The user will
  see the gap in the toast.
- [x] `fs2` 0.4.3 is unmaintained (last release 2018), and it's used only for
  `available_space`. Check whether `fs4` or `rustix`/`sysinfo` is a better
  fit, or run `cargo deny check advisories` to see how it's flagged.
- [x] `game_running_gate` race: `game_running_ack` is a one-shot bool consumed
  by the gate. Check that a confirm modal that is dismissed can't leave
  `ack = true` armed for the next unrelated export. `app.rs:1877` and
  `:1881` set it, and cancelling should clear it.

## UI-thread IO (the audit isn't finished)

Direct `std::fs` calls remain in frame or event handlers. Most are probably
small, but verify each:

- [x] `app.rs`: 594/596 (write), 861 (history read), 946 (history append on
  click), 2015 (`read_dir`), 2063 (`fs::read` in a `filter_map`).
- [x] `pages/config.rs:285` reads a file with `read_to_string`.
- [x] `pages/scripts.rs:1010-1012` writes the script on save.
- [x] `pages/conflicts.rs:147` writes a report.
- [x] `pages/audio.rs:142` opens an audio file, which is probably fine if
  decoding is on the rodio thread.
- [x] `app.rs:2063` is the one to check first. It reads multiple files in an
  iterator, so confirm it isn't a batch of dropped files being read on the UI
  thread.
- [x] Add a debug frame-time log for frames over 16ms, so any remaining
  blocking shows up in practice.

## Structure (the next split)

- [ ] `app.rs` is still 2,169 lines, with 3 `impl App` blocks and about 100
  clones. Split out the confirm/modal handling, the item history persistence,
  the font setup and the update/recovery wiring.
- [ ] `pages/config.rs` (1,668) and `pages/scripts.rs` (1,164) are now the
  largest GUI files. They're acceptable, but they're the next candidates if
  they grow.
- [ ] Every page is still `impl App`, so the split is organizational and not
  yet architectural. Pages can still reach any field. The longer-term goal is
  per-page state structs with `fn ui(&mut self, ctx: &mut PageCtx)`.
- [ ] `cfg.rs` is 1,588 lines in core, and `model.rs` and `archive.rs` are
  each over 1,000. Fine for now.

## Testing

- [x] The GUI crate still has about 8 tests against about 155 in core. Add
  `egui_kittest` render smoke tests per page (empty and populated state).
  This is now much easier because each page is its own file.
- [x] Extract the pure helpers (`cfg_line_matches`, `cfg_numeric_step`,
  `char_to_byte`, `lua_highlight`) and unit test them. Check whether they
  moved into `widgets.rs`, and add multi-byte (CJK, emoji) cases.
- [x] Add tests for the new modules: `jobs.rs` (panic becomes `Failed`,
  single-flight refusal, `RestoreForge` recovery) can be tested without a
  window, and `game_process::is_kcd2_process_name` already looks testable.
- [x] Add a symlink test for the directory-level code, not just archive
  entries (see the next section).

## Safety

- [x] Symlinks in mod folders: the new checks cover archive entries and the
  install destination. No matching checks were seen in `copy_tree`,
  `delete_recursively` or `collect_files` (`pak.rs` and `mods.rs`). Verify
  that a symlink or junction inside a mod folder can't make Trash, delete or
  pack follow it out of the Mods directory, and that a loop can't hang the
  scanner.
- [x] Windows `tasklist` parsing depends on the locale and on the exe name.
  A false negative is the old behaviour, which is acceptable, but test the
  Proton and renamed-exe cases in the doc comment.
- [ ] UnRAR: it's still the main native-code risk. Consider isolating RAR
  extraction in a subprocess, or at least fuzzing it.

## Errors

- [ ] `Error::msg(...)` has about 86 call sites in core and it's still the
  catch-all. The roadmap defers this until a caller needs kinds, but the new
  `JobMsg` results (`Result<_, Error>`) are exactly that caller. For example,
  a "disk full" or "file locked" kind could drive a specific toast and its
  translation.
- [ ] The error strings in core are English-only (like the disk-space
  message), while the UI has 16 languages.
- [x] Good news: no `Result<_, String>` signatures were found left in the GUI
  crate.

## Build, CI and supply chain

- [x] Edition 2024 is still not done (`edition = "2021"`). It's still on the
  roadmap.
- [x] Release provenance (`attest-build-provenance`) and the SBOM are still
  open.
- [x] Make the deny job blocking for licenses and sources on `master`, and
  keep advisories as warn. A permanently non-blocking job tends to get
  ignored.
- [x] Run a CI job for `cargo build --no-default-features` so the new
  update-check feature can't silently rot (the stubs need to compile).
- [x] Coverage reporting (weekly `coverage.yml`, informational).
- [x] Add `cargo-fuzz` targets and Criterion benches.
  All three are still roadmap items.

## Product and docs

- [ ] Export preview and `--dry-run` are still open. They pair naturally with
  the new disk-space and game-running checks.
- [ ] Undo/redo is still the biggest everyday gap. Start with the script
  editor (`TextEdit` has undo built in).
- [ ] README screenshots are still missing.
- [ ] Add a "how to add a page" section to `ARCHITECTURE.md` now that pages
  are separate files.
- [x] Check the new localization keys (`ui_game_running_*`). The diff only
  shows `English.xml` changing, so confirm that the other languages fall back
  sensibly and that `check-localization.py` passes.

## Suggested next order

1. Fix the whitespace in the disk-space message and clear the game-running
   ack on cancel (small).
2. Finish the UI-thread IO audit, starting with `app.rs:2063` and
   `config.rs:285`.
3. Do the directory-level symlink audit and add tests.
4. Add `egui_kittest` smoke tests plus unit tests for `jobs.rs`.
5. Add the `--no-default-features` CI job and tighten deny.
6. Split `app.rs`, then do typed errors, then undo and export preview.
