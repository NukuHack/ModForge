# Porting conventions

How the Blood port of `modforge-parse` was done, distilled so
the next slice (or the next crate) follows the same rules.
The Rust original is the contract; Blood is the target, not
an excuse to redesign semantics.

## Slice shape

- One Rust module per slice, ported in isolation first, then
  integrated into the package. A slice is done when
  `blood check`, `blood test`, and `blood lint` pass in the
  integrated package — not just standalone.
- Namespace mirrors the Rust path: `crate::formats::scene`
  becomes `modforge_parse.formats.scene`; file names mirror
  module names (`scene.blood`, `scene_typed_tests.blood`).
  Several files may share one namespace (data tables,
  generated regions); that is normal, not a smell.
- Public names mirror Rust names, including spellings that
  look wrong. Verbatim game data stays verbatim, misspellings
  included (`strenght`, `situation_frequencys`).
- Port the whole public API of the slice or list exactly what
  is missing and why (blocked dependency, FS shell, seam).
  "Mostly ported" without the list is not a status.

## Semantics first

- Mirror observable behavior exactly: values, ordering,
  warnings, error text where it is user-visible, refusal
  shapes, byte-exact round-trips. Port functionality, not
  bugs — but a quirk the tests pin (escaping rules, legacy
  formats, warn-don't-block) is behavior, not a bug.
- Where Blood forces a shape change, keep the values and
  document the shape: `&T`/`&'static` lookups return owned
  clones, `Arc` becomes owned, `Cow<str>` becomes `str`,
  `usize` becomes `u64`, iterators become `Vec`s, stored
  closures become inline closure parameters, `Result<T, E>`
  becomes a `fails { … }` row naming the payload type.
- Effects are declared, not ambient: pure functions stay
  cap-free; filesystem/clock/random access appears in the
  signature (`needs { std.sys.Fs }`). Add package caps only
  when a slice actually needs them.
- No silent loss, ever. Anything that cannot be carried,
  parsed, or preserved is a warning, a typed refusal, or a
  documented fallback — never a quiet drop. Unedited
  documents render byte-identical; edited renders patch in
  place and verify by reparsing, or refuse.
- Sequential is an acceptable substitute for Rust's parallel
  fan-out if output order and counts are identical; say so in
  the header. Performance claims need measurements
  (`../BENCH.md` style), not vibes.

## Tests are the parity spec

- Mirror the Rust tests assertion-for-assertion with the same
  fixtures before adding new ones. Adapt an assertion only
  where a documented difference forces it, and comment why at
  the assertion.
- Add tests for Blood-specific risks the Rust suite cannot
  cover: generated-input properties (round-trip fixpoints,
  hostile names), refusal paths for blocked seams, interop
  (e.g. pak output read by external tools).
- For a whole-crate port, add two outside-the-suite checks
  before calling it done: a differential run (same generated
  corpus through Rust and Blood, verdicts diffed, every
  mismatch classified known vs new) and a real-data run
  (actual user files through the public API). Both found
  things the mirrored tests could not; see
  `../DIFFERENTIAL.md` and `../E2E.txt`.
- Deterministic seeds for generated tests, so a failure
  reproduces from seed + case order.
- Filesystem tests use `MemFs` with fixed clock/env where the
  module allows it; byte-exact expectations, not substring
  checks, for rendered output.

## Seams and blocked parts

- A seam is a named, local stand-in for a slice that has not
  landed yet (copied helper, minimal node shape, backing
  shim). Rules:
  - It lives in the consuming file or a `*_seam`/`*_stub`
    file, never disguised as the real thing.
  - The header states what it does not do and what rewiring
    looks like (which names to point at the real module,
    which file to delete).
  - Observable contract is preserved as far as possible:
    unedited byte-exact, edits verified, fallback is
    canonical-with-warnings, never lossy-and-quiet.
  - When the real slice lands, rewire and delete the seam in
    the same batch; update tests that pinned seam behavior
    to the Rust-exact output.
- Blocked means no Blood equivalent exists (today: BC6H
  encode, RAR, PPMd/BCJ2/AES-256 7z coders). Mirror the Rust
  signatures as typed refusals with the reason in the
  message. Never fake success, never silently skip. Keep the
  surrounding logic (profiles, guards, classification) fully
  ported so only the codec call sites change when a codec
  lands.
- Before accepting "blocked", check what the first-party
  packages actually expose — `pkg/xz`'s raw LZMA1/LZMA2 and
  BCJ filters turned "7z is blocked" into a container reader
  plus a BZip2 decoder. When the missing piece is a
  well-specified codec/container, writing it in Blood is a
  legitimate slice: same rules as a port (typed errors,
  caps, refusal shapes), verified against an independent
  reference implementation (bcdec_rs vectors, libbz2,
  liblzma), never against itself. Attribute any spec tables
  taken from another implementation.
- Copied helpers are seams too. Prefer calling the canonical
  home (`util`, `paths`, `language`, `pak`) once it exists;
  keep a copy only when its semantics genuinely differ, and
  document the difference in place.

## Generated data

- Tables that are data in Rust stay data in Blood, converted
  by a kept script in `scripts/`, never hand-transcribed.
  Converters assert what the Rust tests assert (lengths,
  sortedness for binary search) and refuse bad input.
- No `include_str!` in Blood: embedded assets become
  raw-string constants via converter (UI strings, cvar TSV).
  Escape `$` as `$$` in generated Blood strings.
- Hand-write what proc macros generated in Rust
  (`const_enum` name tables); there are no user derives.

## Documentation in the slice

- Every file opens with a header: what the Rust module does,
  what was ported, seams/blocked parts, and each deliberate
  difference from Rust. This header is where the next reader
  learns the truth; keep it current when rewiring.
- Comments explain why, especially where behavior looks odd
  but matches Rust or the game. Regression guards say what
  they guard.
- README's module table gets the slice's status updated in
  the same batch.

## C ABI slices

- Coarse only: bytes in, scalar / caller-buffer / callback
  out. No Blood `str`/`Vec` crosses; nothing Blood-allocated
  is returned by pointer. Follow the conventions in
  `ffi.blood`'s header (one callback shape, needed-length
  buffers, negative error codes, trap checking).
- Every new export gets a parity case in `../rust-host/`
  before it counts as done. Unsafe stays contained in the
  host's `mod ffi` with safety comments.

## Integration checklist

1. Copy only the slice's new/changed `.blood` files in;
   never overwrite `package.blood` from a slice — merge caps,
   deps, and FFI symbols deliberately, then `blood pkg lock`.
2. Rename on filename collision, preserving namespaces.
3. `blood check && blood test && blood lint` in the
   integrated package; record the exact test count.
4. Delete seams the slice replaces; fix stale header claims
   ("until X lands") in touched files.
5. Update README status; note remaining seams/differences
   honestly in the report — seam-backed is not "complete".
