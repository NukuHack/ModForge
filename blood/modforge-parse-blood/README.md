# modforge_parse (Blood)

A Blood port of ModForge's Rust parsing crate,
`crates/modforge-parse` — the bytes/files/formats layer of the
KCD2 mod editor: cfg, XML DOM + trivia tree, typed game formats,
pak/archive handling, localization, Lua discovery, DDS/BC
texture codecs, and the data tables behind them. No app state,
merge policy, or UI; that boundary is the Rust crate's and this
port keeps it.

Toolchain is pinned: **Blood 0.0.30** (`toolchain` in
`package.blood`). Blood is pre-alpha with no compatibility
promise before 1.0, so treat the pin as load-bearing and budget
for `blood rewrite` when it moves.

Status at the end of the 2027-01-01 port marathon: **every
Rust module is ported**, including the parts Blood had no
library for — BC1–BC7 decode/encode, BC6H decode, a 7z reader,
and a BZip2 decoder were written in Blood for this port (see
"Written for this port" below). The package is 125 `.blood`
files, ~114k lines: ~36.5k generated UI-string data, ~16k
tests, the rest implementation plus generated tables/fixtures.
**677 tests pass.** Nothing here is wired into ModForge yet;
the C ABI below is the intended seam, proven by a Rust host,
not shipped.

## Check / test / lint

```sh
blood check     # typecheck + ownership (warm: well under a second)
blood test      # full suite (677 tests); -k <pattern> filters
blood lint      # soundness/style/dead-code lints
blood pkg lock  # re-resolve deps after editing package.blood
```

Cold check/test on a fresh copy take tens of seconds; warm
check is ~40–70 ms and warm test ~10 s (measured 2027-01-01 on
a 4-core sandbox under load — see `../../docs/blood/BENCH.md` for numbers and
caveats, including cfg/xml micro-benchmarks vs the Rust crate).

## Modules

Rust LOC counts the module's files including tests
(`src/<mod>.rs` + `src/<mod>/**`), from `../../docs/blood/GAP.md`. Status:
**complete** = API and semantics ported, Rust tests mirrored;
**seam** = ported, but a named piece is a local stand-in to
rewire; **blocked** = no Blood equivalent exists yet (the
remaining blocked pieces are listed after the table; no whole
module is blocked any more).

| Module | Rust LOC | Status | Notes |
|---|---:|---|---|
| formats | 5,785 | complete | blend/prefab/scene/Skald, game-XML registry, typed tables |
| xml | 5,018 | complete | DOM (`xml.blood`) + trivia tree (`xml_trivia.blood`) on `pkg/xml` |
| tex | 3,681 + 444 test | complete* | BC1–BC7 decode+encode, BC6H decode, split sets, KCD assembly, float TIFF; *BC6H encode blocked |
| lua_api | 3,668 | complete | generated API table, converter in `scripts/` |
| cfg | 2,994 | complete | byte-exact render, FS load/save ported; see `CFG_PORT.md` |
| adb | 2,571 | complete | animation databases on xml+pak |
| archive | 2,556 | complete* | zip/tar/gz + 7z (`sevenz.blood`); *compressed RAR, PPMd/BCJ2 blocked |
| pak | 2,309 | complete | own central-directory reader (not `pkg/zip`) |
| data_tables | 1,966 | complete | verbatim game data, misspellings included |
| material | 1,727 | complete | `.mtl` XML |
| files | 1,720 | complete | index/read/clone; `GenericXml` on real trivia backing |
| lua | 1,397 | complete | discovery/completions on the real pak port |
| util | 1,343 | complete | incl. `statvfs` FFI for free space |
| localization | 1,067 | complete | 3-cell + legacy 2-cell rows; UI strings generated |
| xsd | 1,006 | complete | the validation engine itself |
| inventory | 822 | complete | mod-content classification |
| movie | 765 | complete | `.gfx`/`.bk2` header metadata |
| catalog | 753 | seam | local `XmlNode` shape; `load` bridges the real xml port into it |
| storm | 736 | complete | STORM model on trivia backing |
| json_trivia | 669 | complete | ordered keys, spelling/layout preserved |
| entities | 611 | seam | model/render complete; folder/pak collector IO shell not ported (pure core is) |
| image | 524 | complete | profiles/prefs/raster; DDS decode/encode delegate to `tex.codec` |
| log | 419 | complete | hand-written level names (no const_enum) |
| props | 417 | complete | `java.util.Properties` compatible |
| skin | 382 | complete | `.skin` vertex-color patching |
| tbl | 381 | complete | binary `.tbl` inspector |
| paths | 257 | complete | canonical casing, case-insensitive lookup |
| mods | 192 | complete | modid rules + `mod_order.txt` |
| language | 187 | complete | identity-spelling lookup |
| error | 185 | seam | shared error vocabulary; Zip/Tex/Image carry message text, not typed payloads |
| lib | 61 | complete | `package.blood` |

Plus `ffi.blood` (C ABI, below), `property_tests.blood`
(generated-input round-trip properties), the new-code files
below (`bc.blood`, `bc_encode.blood`, `sevenz.blood`,
`bzip2.blood`, `tiff_write.blood`), and generated data files
(`ui_strings_data.blood`, `cfg_catalog_data.blood`,
`unicode_tables.blood`, table files under `data_tables`,
`*_fixtures.blood`).

## Written for this port

Blood 0.0.30 has no DDS/BC codec, no 7z container, and no
BZip2, so those were written here rather than seamed off:

- **`bc.blood` / `bc_encode.blood`** (`modforge_parse.tex.bc`,
  `…bc_encode`) — BC1–BC5 and BC7 decode *and* encode, BC6H
  (UF16/SF16) decode to f32. Decoders verified against
  bcdec_rs vectors (the decoder rusty_dds mirrors) and Pillow;
  encoders are cluster-fit, deterministic, and round-trip
  tested (BC7 photo content ~40.7 dB PSNR vs BC3's ~36.8).
  `tex_codec.blood` wires them into DDS container
  decode/encode with rusty_dds-exact header shape and mip
  generation. BC7 partition tables in `bc7_partitions.blood`
  are spec data extracted from bcdec_rs (MIT, attributed).
- **`tiff_write.blood`** — baseline TIFF writer whose
  RGBA32Float/RGBA8/Gray8 output is **byte-identical** to the
  Rust `tiff` crate's (hash-pinned in tests), so BC5-normal
  float-TIFF export matches what ModForge already shipped.
- **`sevenz.blood`** (`modforge_parse.archive.sevenz`) — 7z
  listing + extraction: plain and encoded headers, solid
  folders, substream CRCs, UTF-16 names. Coders decoded:
  Copy, LZMA1, LZMA2, Delta, Deflate, BCJ (x86/ARM/ARM-Thumb/
  ARM64/PPC/IA64/SPARC/RISC-V, via `pkg/xz` filters), and
  BZip2 and Deflate64 (below) — i.e. essentially every
  ordinary mod `.7z`,
  including 7-Zip's default LZMA1-solid + compressed-header
  shape. `archive.blood` extracts through it under the same
  guards as zip/tar.
- **`bzip2.blood`** (`modforge_parse.archive.bzip2`) — full
  BZip2 decoder (Huffman/MTF/BWT/RLE, block + combined CRC,
  multi-stream), tested against libbz2-generated fixtures;
  ~55 MB/s on repetitive data in the sandbox.
- **`deflate64.blood`** (`modforge_parse.archive.deflate64`) —
  Deflate64 inflate (64 KiB window, symbol-285 long matches),
  fixtures cross-checked against `unzip`'s Deflate64 support.

## Blocked / refused by name

Everything left is a typed refusal with the reason in the
message — never a fake success — and listing/inspection still
works where the container allows it:

- **BC6H encode** (decode is done). HDR cubemap *import*
  refuses; export/tonemap paths work.
- **Compressed RAR extraction.** RAR4/RAR5 listing and
  stored-entry extraction are in-process (`rar.blood`,
  spec-crafted fixtures — no reference archiver in the
  sandbox); compressed entries refuse by method name and
  the subprocess seam (`RarExtractor.Subprocess`,
  `--extract-rar <archive> <staging>`, 10-minute timeout,
  `warning: ` lines on stderr) is kept exactly, so a host
  binary that can extract RAR still plugs in.
- **7z coders PPMd, BCJ2** (AES-256 decrypts with a
  password, install/repack/list included), and
  Zstandard/LZ4/Brotli plugin coders: `UnsupportedCoder`
  naming the coder; entry listing still works.
- **ASTC and float/16-bit/typeless DXGI DDS formats** that
  `tex.set` cannot name: typed unsupported refusal on decode.

Remaining seams (ported, named, documented in-file):
`catalog`'s local `XmlNode` shape bridged from the real xml
port, `entities`' collector IO shell (pure candidate core is
ported), and `error`'s Zip/Tex/Image variants carrying
Display text instead of typed payloads.

## Verification

- **677 tests** in-package: Rust tests mirrored
  assertion-for-assertion, plus Blood-specific additions.
- **Property tests**: 12,200 generated cases (cfg fixpoint/
  byte-exact, XML trivia unedited/attr-edit/insert-delete,
  JSON trivia, pak round-trip + determinism, archive guards
  vs 5,000 hostile names), deterministic seeds, no failures.
- **Differential vs Rust**: 610 generated documents
  (cfg/xml/mod_order/JSON) through both implementations —
  94.3% identical verdicts; 14 diffs were the known
  strict-XML-scanner class below, and the 3 new divergences
  found (cfg warning spacing, `&#0;` char refs, JSON lone
  surrogates) were fixed and pinned. See `../../docs/blood/DIFFERENTIAL.md`.
- **Real mods end-to-end**: 12 of the user's uploaded mod
  zips, 2,251 files — install + inventory + parse everything:
  686/686 materials and 104/104 adb databases serialize
  byte-exact, 499/499 parsed XML trivia-exact, 10,839
  localization entries, no new bugs. See `../../docs/blood/E2E.txt`.
- **Benchmarks** (`../../docs/blood/BENCH.md`, sandbox under load, treat as
  ranges): warm `blood check` ~40–70 ms; cfg parse+render of
  a 10k-line cfg ~8–13 ms (comparable to Rust); XML DOM parse
  ~15–24 MB/s (Rust ~1.7–2.6× faster); BC3 1024×1024 decode
  ~9–12 ms, encode ~0.44 s; BC7 encode ~6 s/Mpix.

Not verified: Windows/macOS (Linux x86_64 sandbox only), GUI
(none here), and base-game-scale roots (sequential collection
cost is documented per module).

## C ABI and the Rust host proof

`ffi.blood` is the coarse-slice boundary for calling this
package from Rust: bytes in, scalar / caller-buffer / callback
out. Eleven `mf_*` exports: `mf_classify_mod_id`,
`mf_parse_mod_order`, `mf_cfg_render`, `mf_cfg_check`,
`mf_tbl_inspect`, `mf_pak_list`, `mf_pak_read_entry`,
`mf_dds_info`, `mf_dds_decode`, `mf_archive_list`,
`mf_archive_list_password`. The header
of `ffi.blood` is the contract (one callback shape,
needed-length buffer pattern, UTF-8 rules, trap checking via
`blood_last_trap_code()`); read it before adding an export.

`../rust-host/` is a standalone Cargo proof: its `build.rs`
runs `blood build --release --emit staticlib` on this package
and links it (staticlib ~2.84 MiB with tex/archive reachable
from the exports), all `unsafe` contained in one `mod ffi`,
safe wrappers + parity assertions above it.

```sh
cd ../rust-host && cargo run --release
```

Caveats for shipping any slice: Windows and Intel macOS have
no Blood `staticlib` (cdylib/DLL only), and library builds only
include `@export`-reachable code.

## Caps and dependencies

`package.blood` declares caps `Fs, Env, Clock, Random,
Scheduler, Process` (same for tests). Pure modules stay
cap-free by signature — effects are declared per function
(`needs { std.sys.Fs }` etc.), so the package-level list is
the union, not a blanket grant each module uses.

First-party Blood deps, all `source: .Blood`: `xml` (token
scanner under the DOM/trivia ports), `zip` and `tar`
(`caps: []`; archive), `image` (`caps: []`; raster decode),
`xz` (`caps: []`; raw LZMA1/LZMA2 + BCJ filters for sevenz).
FFI allowlist: `mf_*` exports, `@indirect` (callbacks), and
`statvfs` (util free-space query, Linux layout).

## Generated data and converters

Data tables and test fixtures are generated by scripts in
`scripts/`, kept with the package. Edit the Rust/asset source
(or the fixture generator) and re-run; do not hand-edit
generated rows. After regenerating, run
`blood check && blood test && blood lint` — tests assert table
lengths/order against the Rust originals.

| Script | Regenerates |
|---|---|
| `convert-lua-api.py` | GENERATED region of `lua_api.blood` from Rust `lua_api.rs` |
| `convert-data-tables.py` | data-table files from Rust `data_tables/*.rs` |
| `convert-game-xml-registry.py` | `game_xml_registry.blood` |
| `convert-ui-strings.py` | `ui_strings_data.blood` from ModForge `assets/localization/*.xml` |
| `convert-adb-tables.py` | `KNOWN_PROCEDURALS`/`KNOWN_COLLIDER_MODES` rows (stdout, splice into `adb.blood`) |
| `convert-material-known-tables.py` | material `KNOWN_*` tables (stdout; refuses unsorted) |
| `convert_skald_sections.py` | `skald_sections.blood` |
| `extract_bc7_partitions.py` | `bc7_partitions.blood` from a bcdec_rs `lib.rs` (spec tables, MIT) |
| `make-sevenz-fixtures.py` | `sevenz_fixtures.blood` (hand-crafted 7z containers; LZMA/BCJ payloads via Python stdlib, BCJ x86 cross-checked against liblzma) |
| `make-bzip2-fixtures.py` | `bzip2_fixtures.blood` (Python stdlib bz2 / libbz2 reference) |

Also generated, regenerated from their named sources:
`cfg_catalog_data.blood` (bundled cvar TSV embedded verbatim)
and `unicode_tables.blood` (decomposition tables for archive
collision keys; Blood 0.0.30 has no NFC).

## Known differences from the Rust crate

Each file header documents its own; the recurring ones:

- **Strict XML scanner.** `pkg/xml` validates XML 1.0 names/
  chars, `--` in comments, `]]>` in text, and reserved `xml`
  PI targets. Documents the forgiving quick-xml loader accepted
  (e.g. `<!-- a -- b -->`) do not parse here at all, instead of
  falling back to canonical serialize with lossy warnings.
  Scanner-fault error text is ours, not quick-xml's.
- **Owned clones instead of references.** Blood views cannot
  escape the borrow, so lookups that returned `&T`/`&'static`
  rows return clones; `Arc` sharing becomes owned values;
  `Cow<str>` becomes plain `str`. Values identical, allocation
  differs.
- **Sequential where Rust parallelized.** Pak indexing,
  collection, batch texture conversion, and similar fan-outs
  run on one thread with the same output order and counts;
  wall time on base-game-scale roots differs.
- **`str` paths in most modules.** Non-UTF-8 on-disk names
  cannot be addressed where Rust used `PathBuf`/`OsStr`
  (pak, archive, util, files, adb…). A few modules
  (lua, error, paths) use lossless `std.path.OsPath`.
- **Compressed/encoded bytes differ.** Pak/archive writing
  is deterministic and self-consistent (sorted entries,
  deflate level 9, ZIP-epoch timestamps) but not
  byte-identical to Rust's zlib-rs output; BC encoder byte
  choices likewise differ from rusty_dds (header shape, mip
  sizes, and decoded pixels are the contract). Float TIFF is
  the exception: byte-identical to the Rust crate.
- **Error text.** Display strings are kept byte-identical
  where the Rust text is the contract; where the source error
  came from a Rust crate or the OS (zip, image, `io::Error`),
  Blood's equivalent text differs — e.g. `Io` renders
  kind+path because Blood's `IoError` keeps no OS string.
- **Whole-archive reads in `archive`.** Zip and 7z are read
  in-memory (7z also holds one decoded solid folder); Rust
  streamed entries from disk. Guard caps are unchanged, but
  a multi-GB archive needs RAM for the compressed bytes plus
  one entry/folder. Tar streams; gzip decompresses in memory
  under the expanded budget. Tar FIFO/device entries abort
  instead of being skipped.
- **No free-space query in std.** `util.available_space`
  calls libc `statvfs` via FFI (Linux struct layout);
  archive/pak prechecks use it and proceed on a failed query,
  like Rust's unanswerable-query path. Windows/macOS need
  their own query behind the same service.
- **Supersets where Blood is broader.** Raster decode accepts
  GIF/QOI/PPM and footerless TGA that Rust's `image` build
  could not sniff; decode pixel cap is 67.1M px vs Rust's
  512 MiB allocation limit. Float TIFF *input* decodes via
  `pkg/image` to RGBA8 (clamped) instead of Rust's
  tonemapping path.

## Further reading

- `../../docs/blood/GAP.md` — pre-port gap analysis: per-module inventory,
  dependency mapping, blockers as they looked before the
  marathon (tex/archive blockers have since been written
  around; see above), effort estimate.
- `../../docs/blood/BENCH.md` — check/test/build timings and micro-benchmarks
  vs Rust, with caveats.
- `../../docs/blood/DIFFERENTIAL.md` — Blood-vs-Rust verdict diff over 610
  generated documents.
- `../../docs/blood/E2E.txt` — real-mod end-to-end run output.
- `PORTING.md` — conventions for porting the next slice.
- `CFG_PORT.md` — cfg slice notes.
