# modforge-parse → Blood: gap analysis

Inventory only, 2027-01-01. Source: `~/workspace/ModForge/crates/modforge-parse`
(local master `11947a6`, 46,613 LOC incl. tests, 86 files).
Target: Blood clone at `~/workspace/blood` (v0.0.30 skill/docs; read as text only,
nothing executed). LOC below counts every line in the module's files, tests included
(`src/<mod>.rs` + `src/<mod>/**`); the crate total reconciles:
46,169 in `src/` + 444 in `tests/tex_kcd.rs` = 46,613.

## TL;DR

- **~90% of the crate is portable to Blood today** (~42.1k of 46.6k LOC). Blood's
  first-party packages cover zip, tar, deflate/gzip/zstd, XML scanning, JSON, and
  png/jpeg/webp/bmp/tga/tiff image codecs — most of this crate's external deps have
  a direct equivalent.
- **Blocked ~4.5k LOC (10%)**: `tex` (DDS/BC1–BC7 decode+encode — no DDS or BC codec
  anywhere in Blood's `pkg/` or `std/`) and the 7z/rar extraction slice of `archive`
  (no 7z container, LZMA1, PPMd, BZip2, or RAR in Blood; `pkg/xz` is XZ/LZMA2 only).
- **The real cost is not the language, it's the boundary.** The crate exposes ~565
  `pub fn` / ~842 public items and `modforge-core` consumes its types (XML DOM,
  trivia trees) directly. A C-ABI port therefore cannot be function-by-function;
  it has to be coarse slices (bytes in → bytes/result out) or eventually include
  core. Plus Windows has no Blood `staticlib` (cdylib/DLL only,
  `blood/docs/targets.md`), so any shipped slice is a DLL on Windows.
- **Recommended first slice: `cfg`** (2,994 LOC, 874 test LOC, one external dep,
  pure text, byte-exact round-trip contract, naturally bytes-in/bytes-out).

## 1. Per-module inventory

External deps are actual `crate::` path uses in the module (not word matches).
Internal coupling that matters for ordering: `xml` and `util` are the hubs
(adb/catalog/entities/files/formats/localization/material/storm/xsd all sit on
`xml`; nearly everything sits on `util`); `pak` underlies
adb/archive/catalog/entities/files/inventory/localization/material/xsd;
`files`↔`tex` reference each other.

| Module | LOC | What it does | Ext. deps | Blood equivalent | Difficulty |
|---|---|---|---|---|---|
| formats | 5,785 | Typed parsers: blend spaces, prefabs, scene/Skald graph, game-XML registry (2,078), typed tables; lossless round-trip | serde_json | `std.json` (+ own json_trivia port); sits on `xml` port | **hard** — biggest module, registry is data+logic, Skald graph model; no missing library |
| xml | 5,018 | Ordered XML DOM (1,133) + trivia tree (2,887) preserving comments/layout/encoding, BOM/UTF-16 sniffing | quick-xml | `pkg/xml` token scanner (comments/CDATA/PI as tokens, attrs in order, no external entities) | **hard** — scanner is a good substrate, but DOM+trivia+UTF-16 decode and byte-exact patching are all own code on top; foundation for ~10 modules |
| tex | 3,681 (+444 integ. test) | Split-DDS set loader, DDS decode/encode, KCD→TIFF/raw pipeline, replace/thumbnail | rusty_dds, tiff, image | `pkg/image` covers TIFF/PNG/etc.; **no DDS, no BC1–BC7** | **blocked** — BC decode/encode (incl. BC6H, BC5 float-TIFF normals) has no Blood equivalent; writing a BC7 encoder is a project of its own |
| lua_api | 3,668 | Generated KCD2 ScriptBind API table for autocomplete (do-not-edit, script-generated) | — | plain data tables in Blood; regenerate from same sources | **trivial** — mechanical data conversion; generator script retarget |
| cfg | 2,994 | CryEngine `key = value ; comment` config parse/render, byte-exact | indexmap | `std.OrderedMap` | **moderate** — pure text, self-contained (error/paths/util only), but render-fixpoint edge cases are subtle; 874 test LOC pin them |
| adb | 2,571 | Animation databases (`.adb` XML, Mannequin fragments) | — (via xml/pak) | on `xml`+`pak` ports | **moderate** — typed XML layer, no missing library |
| archive | 2,556 | Install/re-pack mods from zip/tar/tar.gz/7z/rar, zip-slip/bomb guards, staging | zip, tar, flate2, sevenz-rust2, unrar, unicode-normalization | `pkg/zip`, `pkg/tar`, `std.compress.gzip`, `std.text.nfc`; **no 7z, no rar** | **hard, partly blocked** — zip/tar/gz fine; 7z (LZMA1/PPMd/BZip2/AES) and rar extraction have no Blood package (subprocess fallback already exists for rar: `RarExtractor::Subprocess`) |
| pak | 2,309 | PAK = ZIP: seek-based central-directory scan, on-demand entry read, deterministic deflate-9 write, progress/cancel | zip | `pkg/zip` (deterministic writer, `raw_compressed` preserved) + `std.compress.deflate`; `std.sys.Fs.mmap_ro` | **hard** — `pkg/zip` is whole-archive-in-memory (`Archive.from_bytes`, defaults 256 MiB / 16,384 entries, raisable) with no seek/streaming reader; base-game-scale scan needs an own mmap central-directory reader in Blood. Stored-closure progress sink (`Arc<dyn Fn>`) must become a service/enum |
| data_tables | 1,966 | Verbatim game data tables (buff params 904, entries, value enums, languages…) | — | plain data tables | **trivial** — data conversion; keep verbatim incl. misspellings |
| material | 1,727 | Materials (`.mtl` XML) | — (via xml/pak) | on `xml` port | **moderate** |
| files | 1,720 | Index every file in a source (game/mod/pak) by name+size without decompressing; read/clone on demand; generic XML doc | — (via pak/formats/tex/xml) | on `pak`+`xml` ports | **hard** — depends on pak seek-scan performance and tex; classification logic itself is plain |
| lua | 1,397 | Lua entry-point/module discovery (`Scripts/Mods/<modid>.lua`, `Script.LoadScript`) — not an interpreter | — (via lua_api/pak) | plain text/path logic (`pkg/lua` interpreter not needed) | **moderate** |
| util | 1,343 | String/number helpers, interning pools, uuid, disk-space precheck, temp dirs | indexmap, rustc-hash, uuid, fs4 | `std.OrderedMap`, `std.Uuid`, `std.hash` fast hashes; **no free-space query** | **moderate** — small FFI shim for `available_space` (statvfs/GetDiskFreeSpaceEx); interning perf needs re-measurement (Blood `Map` is unseeded) |
| localization | 1,067 | Localization table XML (3-cell and legacy 2-cell rows), language paks | indexmap | `std.OrderedMap`, on `xml`/`pak` ports | **moderate** |
| xsd | 1,006 | Generic XSD schema validation for table XML | — (via xml/pak) | on `xml` port; no XSD package in Blood, but this module *is* the engine | **moderate** |
| inventory | 822 | Classify mod contents from loose files + pak central directories | — (via files/pak/paths) | on `pak` port | **moderate** |
| movie | 765 | Read-only `.gfx` (Scaleform) / `.bk2` (Bink 2) header metadata; capped inflate of gfx head | flate2 | `std.compress.deflate`/`gzip`, `std.bytes.Reader` | **trivial** — bounded binary header parsing |
| catalog | 753 | Item validation vs `item.xsd` + vanilla ranges | const_enum, indexmap | hand-written name tables (no proc macros), `std.OrderedMap` | **moderate** |
| storm | 736 | STORM script model/parse/serialize on trivia backing | — (via xml) | on `xml` port | **moderate** |
| json_trivia | 669 | Raw-token JSON tree: ordered keys, spelling/layout preserved, diff-sync + reparse verify | serde_json | `std.json` (Value/Number preserve exact number text) + own token layer | **moderate** — same shape as xml trivia; duplicate-key refusal must be kept |
| entities | 611 | Entity definitions (`.ent` XML) | — (via xml/pak) | on `xml` port | **moderate** |
| image | 524 | Texture import profiles, KCD converter prefs, icon decode | image, rusty_dds | `pkg/image` decode (png/jpeg/webp/bmp/tga/tiff); DDS part blocked with `tex` | **moderate** (DDS profile bits blocked) |
| log | 419 | Append-only session log file, capped, UTC lines | const_enum | `std.sys.Fs`, `std.time`; hand-written level names | **trivial** |
| props | 417 | `java.util.Properties` compatible reader/writer (escaping) | indexmap | `std.OrderedMap` | **trivial** |
| skin | 382 | CryEngine `.skin` hiding-group patching (vertex-color alpha bits) | — | `std.bytes.Reader`/slices | **trivial** — bounded binary patch |
| tbl | 381 | Read-only inspector for binary `.tbl` tables (reverse-engineered format) | — | `std.bytes.Reader` | **trivial** |
| paths | 257 | On-disk/in-pak path spellings, case-insensitive child lookup, canonical casing | — | `std.path`, `std.sys.Fs` | **trivial** — watch non-UTF8 paths: Blood paths are `str`-based, Rust `PathBuf` is OsStr |
| mods | 192 | Modid validity rules + `mod_order.txt` append | — | plain text | **trivial** |
| language | 187 | `Language` as reference into `LANGUAGES` table, identity-spelling lookup | — | view/index into data table (Blood views carry origins, no lifetime params) | **trivial** |
| error | 185 | Typed error enum (Io/Msg/Zip/Tex/Image/DiskSpace/UnsafePath/Limit/Cancelled/Parse) | zip, image (error types only) | Blood `fails { … }` rows / error enum; boundary needs codes | **trivial** in Blood, but every C-ABI slice must map it to codes+message buffer |
| lib | 61 | Module list + boundary rule | — | package manifest | **trivial** |

Difficulty totals: trivial 8,880 · moderate 16,220 · hard 17,388 · blocked 4,125
(tex 3,681 + 444 integration test). Archive's blocked 7z/rar slice is inside its
2,556 (extract_7z/extract_rar + guards), estimated ~300–500 LOC of it.

## 2. Dependency mapping (Cargo.toml → Blood)

Evidence is from the clone: `blood/pkg/` listing (86 packages), `blood/std/`,
package READMEs, `blood/skills/blood/SKILL.md`.

| Rust dep | Used by | Blood equivalent | Verdict |
|---|---|---|---|
| const_enum | catalog, log (2 `VariantName` derives) | none — no user proc macros/derives in Blood docs; `@derive` is first-party only | **gap, tiny** — hand-write 2 name tables |
| rusty_dds | tex, image (13 uses) | none — no DDS/BC in `pkg/image` format table (PNG/JPEG/GIF/WebP/BMP/QOI/PPM/TGA/TIFF) or elsewhere in pkg/std | **blocked** — BC1–BC7 decode+encode, BC6H, split-DDS surfaces |
| tiff | tex (3 uses) | `pkg/image` TIFF decode/encode (8/16-bit, PackBits/LZW/Deflate) | **mostly covered** — but tex writes `RGBA32Float` TIFF for BC5 normals (`tex/convert.rs:236`); Blood `tiff_encode` is 8/16-bit only, no float TIFF |
| serde_json | formats, json_trivia (24 uses) | `std.json` derive + Value + `std.json.Number` exact-text numbers (`std/json/`) | **covered** |
| indexmap | cfg, catalog, localization, props, util | `std.OrderedMap` (insertion order kept on remove); `std.Map` keeps order until remove | **covered** |
| rustc-hash | util (interning/dedup pools) | `std.hash` fast hashes (fnv1a, mix64…); `Map`/`Set` unseeded, `std.SecureMap` for untrusted keys | **covered, re-measure** — short-key pool perf was the reason for FxHash; Blood map hashing needs benchmarking at base-game scale |
| quick-xml | xml (13 uses) | `pkg/xml` bounded token scanner: comments/CDATA/PI/declaration tokens, attrs in document order with original quote byte, entity decoding, no external entities (`pkg/xml/README.md`) | **covered as substrate** — DOM/trivia/UTF-16 layers are own code either way |
| zip | pak, archive, error (41 uses) | `pkg/zip`: deterministic writer, fixed timestamp, ZIP64, `raw_compressed` + `put_entry` for lossless rewrite, CRC verified (`pkg/zip/README.md`) | **covered with a shape change** — in-memory `Archive.from_bytes` only, no seek/streaming reader; default caps 256 MiB archive / 16,384 entries / 64 MiB entry (all raisable via `Options`), methods 0+8 only, encryption refused |
| tar | archive (20 uses) | `pkg/tar` USTAR/GNU/PAX reader+writer, chunked, `caps: []` | **covered** |
| flate2 | archive, movie | `std.compress.deflate` (raw DEFLATE read+write), `std.compress.gzip`, `std.compress.zstd` | **covered** — deflate level-9 output bytes will differ from zlib-rs; pak determinism is self-consistent, not byte-identical to Rust output |
| sevenz-rust2 | archive (extract only; aes256+bzip2+ppmd features) | none — no 7z package; `pkg/xz` is XZ/LZMA2, not 7z/LZMA1; no PPMd/BZip2 package; AES is GCM-only (`pkg/crypto`), 7z needs AES-256-CBC | **blocked** |
| unrar | archive (1 use) | none — no rar package in pkg/ | **blocked** (existing subprocess-extractor seam can stay) |
| image | tex, image, error (57 uses) | `pkg/image`: PNG/JPEG/WebP/BMP/TGA/TIFF decode+encode, resample — exactly the enabled feature set (png/jpeg/tga/tiff/bmp/webp) | **covered** (float TIFF caveat above) |
| uuid | util (v4 gen/parse) | `std.Uuid` v4+v7, parse/format (`std/uuid.blood`) | **covered** |
| unicode-normalization | archive (NFC collision keys) | `std.text.nfc`/`nfd`, UAX #15, Unicode 18 tables (`std/text/norm.blood`) | **covered** |
| fs4 | util (`available_space` precheck) | none found in `std/sys` — no statvfs/free-space query | **gap, tiny** — one FFI call per OS via `extern service` |

Net: 10 of 16 deps covered outright, 2 tiny gaps (const_enum, fs4), 1 shape
change (zip), 1 partial (tiff float), 2 blocked (rusty_dds, sevenz-rust2/unrar).

## 3. Blockers (verified from clone docs, not guessed)

1. **DDS/BC codecs.** No DDS container and no BC1–BC7/BC6H codec in `pkg/` or
   `std/`; `pkg/image/README.md` format table ends at TIFF. Blocks `tex`
   (3,681 + 444 test LOC) and the DDS bits of `image`. Options: keep tex in Rust
   behind the same C ABI, FFI a C codec (none currently vendored), or write BC
   decode (feasible, weeks) and BC7 encode (hard, quality-sensitive) in Blood.
2. **7z and rar extraction.** No 7z/rar package; `pkg/xz` covers XZ/LZMA2 only,
   and 7z additionally needs LZMA1, PPMd, BZip2, BCJ and AES-256-CBC — none in
   pkg/. Blocks part of `archive` (mod install from .7z/.rar). The existing
   `RarExtractor::Subprocess` seam shows the fallback shape.
3. **Windows staticlib.** `blood/docs/targets.md`: windows-x64 and macos-x64 are
   cdylib-only (no `staticlib`); Windows is "experimental in 0.x". A shipped
   Blood slice means a DLL on Windows + import lib, with packaging/signing
   consequences for ModForge's 6-platform release. Linux/macOS-arm64 staticlib
   is fine.
4. **No proc macros / user derives.** `@derive` exists but only first-party
   derives are documented (`blood/docs/guide/language.md`); const_enum's
   `VariantName` and any future derive-style codegen must be hand-written or
   script-generated (lua_api/data_tables already are script/data shaped).
5. **No `dyn`, associated types, or generic trait methods**
   (`blood/docs/guide/traps.md`, "Not here yet"); stored closures cannot capture.
   In this crate the impact is contained: `dyn Read` in archive guards,
   `Arc<dyn Fn>` progress sink in pak, `dyn Error` source — all redesignable as
   enums/services, but they are redesigns, not transliterations.
6. **Zip reader shape.** `pkg/zip` is whole-archive-in-memory with configurable
   caps; there is no seek-based central-directory reader. Pak's current design
   (scan names from central directory without decompressing, read entries on
   demand, mods >1 GiB warned not refused) needs an own mmap-based reader in
   Blood (`std.sys.Fs.mmap_ro` exists, `blood/docs/guide/perf.md`) plus
   per-entry `std.compress.deflate` inflate. Doable, but it's new code with
   base-game-scale perf obligations, not a dep swap.
7. **Pre-alpha churn.** Blood v0.0.30, no backward compatibility before 1.0,
   roughly daily releases, outside PRs not accepted (issues only, clean-room).
   Any port must pin a toolchain version and budget for `blood rewrite`
   migrations; a bug in Blood itself cannot be PR'd around.
8. **Boundary granularity.** ~565 public functions and core consuming parse
   types directly mean a partial port needs coarse C-ABI slices with serialized
   inputs/outputs (buffers + error codes; Blood traps return zero +
   `blood_last_trap_code()`, memory freed before return, caller-provided
   buffers — `blood/examples/c-host/README.md`). Chatty DOM-style APIs
   (xml trivia, formats registry) do not slice well; they port when their
   consumers port, or stay Rust.

Not blockers, despite first impressions: XML (pkg/xml scanner is a strong
substrate), JSON, zip writing/lossless rewrite (`raw_compressed`/`put_entry`),
tar, gzip, image formats, uuid, NFC normalization, ordered maps, Lua (parse
crate doesn't interpret Lua).

## 4. Suggested port order

Self-contained pure modules first; each slice behind a coarse C ABI
(bytes in → bytes/status out, caller buffers, error code + message), Rust side
keeps the current API as a shim so core/GUI don't change.

1. **`cfg` — recommended first slice.** 2,994 LOC, 874 test LOC, only dep is
   indexmap→`std.OrderedMap`, internal deps error/paths/util only. Pure text,
   byte-exact render contract, and its test suite encodes the nasty
   render-fixpoint cases. C-ABI shape: parse+render round-trip, get/set key.
   Proves toolchain, build.rs integration, Windows DLL packaging, and parity
   testing on something real but bounded.
2. **Trivial bundle:** props, mods, language, paths, log, error-mapping,
   data_tables + lua_api (scripted data conversion). ~8.9k LOC, mostly
   mechanical; establishes data-table generation in Blood.
3. **Binary headers:** tbl, skin, movie. Bounded, `std.bytes.Reader`, good tests.
4. **json_trivia** on `std.json` — rehearses the trivia/diff-sync pattern
   before the XML version.
5. **xml** (DOM + trivia on `pkg/xml`) — the foundation slice; hard, but it
   unlocks adb/material/entities/storm/localization/xsd/catalog/formats.
   Needs UTF-16/BOM handling and byte-exact patch parity tests from day one.
6. **Typed XML layer:** entities, storm, localization, adb, material, xsd,
   catalog, then **formats** (largest; registry data conversion + Skald).
7. **pak** — own mmap central-directory reader + `pkg/zip` writer path;
   perf-gate against base-game-scale paks before switching. Then inventory,
   files, lua.
8. **archive** zip/tar/gz paths; 7z/rar stay Rust or subprocess until Blood
   grows packages.
9. **tex / image-DDS:** stays Rust indefinitely (or until a BC codec exists in
   Blood); image profiles can move earlier.

## 5. Totals and effort

- Portable now: **~42.1k LOC (90%)** — trivial 8,880 + moderate 16,220 +
  hard 17,388, minus archive's ~0.3–0.5k blocked 7z/rar slice.
- Blocked: **~4.5k LOC (10%)** — tex 4,125 incl. integration test, plus
  archive's 7z/rar extraction. These are user-visible features (textures,
  archive install), so "90% portable" is not "90% of the product".
- Effort, focused agent-hours, assuming: Blood toolchain installs and works
  as documented; existing Rust tests are ported as the parity spec (not
  rewritten weaker); byte-exact round-trip parity is required; core/GUI stay
  Rust behind C-ABI shims per slice; one agent, no GUI eyeball time counted;
  Blood version pinned, migration churn excluded.

  | Band | LOC | Rate assumption | Hours |
  |---|---|---|---|
  | trivial (data-heavy: 5,634 of it is generated tables) | 8,880 | scripted conversion + ~120 LOC/h rest | 40–60 |
  | moderate | 16,220 | 60–100 LOC/h incl. test port | 160–270 |
  | hard (formats/xml/files/pak/archive) | 17,388 | 30–60 LOC/h incl. test port | 290–580 |
  | C-ABI shims, build.rs/CI for 6 platforms, Windows DLL packaging, parity harness | — | — | 60–120 |
  | **Total portable** | **~42.1k** | | **~550–1,030 agent-hours** |

  The `cfg` first slice alone: roughly **25–45 agent-hours** including the
  build/packaging proof, most of it parity tests rather than the parser.
  Blocked parts are excluded, not estimated: a BC7 encoder or a 7z reader in
  Blood would each be a separate multi-week project with quality/perf risk,
  and neither is needed if tex/archive-extraction stay Rust behind the ABI.

Honest bottom line: the language and libraries are *not* the obstacle for
90% of this crate — Blood's packages map onto its deps unusually well. The
obstacles are the C-ABI boundary shape against core, Windows DLL packaging,
pre-alpha churn, and the two codec holes (DDS/BC, 7z/rar). A `cfg`-first
slice buys real evidence on all four for a few dozen hours; a full-crate
commitment before that evidence would be faith, not engineering.
