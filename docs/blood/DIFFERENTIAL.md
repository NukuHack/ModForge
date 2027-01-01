# Differential test: Blood port vs Rust original

Corpus: 610 files (220 cfg, 220 xml, 110 mod_order, 60 json), seeded
generator `gen_corpus.py`. Blood harness ran clean (610 verdict lines,
~14 s); Rust harness output was already present. `compare.py` output in
`compare_out.txt`; raw verdicts in `blood_out.txt` / `rust_out.txt`.

## Agreement

| kind | agree | differ |
|---|---:|---:|
| cfg | 201/220 (91.4%) | 19 |
| xml | 205/220 (93.2%) | 15 |
| mod | 110/110 (100%) | 0 |
| json | 59/60 (98.3%) | 1 |
| **total** | **575/610 (94.3%)** | **35** |

35 differing files = 14 known documented differences + 21 files from
3 new divergences (one root cause each).

## Known documented differences (14 files)

All cited in `modforge-parse-blood/README.md` "Known differences"
(strict XML scanner) and the `xml.blood` header: `pkg/xml` validates
XML 1.0 names/chars, `--` in comments, `]]>` in text, reserved `xml`
PI targets; scanner-fault error text is the port's, not quick-xml's.

- Strict-scanner rejections where Rust's forgiving loader parsed (8):
  `xml_018/019/020` (`--` in comment), `xml_025` (`<?XML …?>`),
  `xml_029/030` (`]]>` in text), `xml_033` (`<1bad/>`),
  `xml_041` (raw `0x01` control char; trivia agrees byte-exact,
  only the DOM parse differs).
- Detailed-error text/column only, same accept/reject verdict (6):
  `xml_009` (truncated UTF-16), `xml_010` (mismatched close),
  `xml_011` (stray close), `xml_012` (unquoted attr),
  `xml_028` (unterminated CDATA), `xml_035` (`<root / >`).

## New divergences (3 root causes, minimized in `mini/`)

Verified by re-running both harnesses on `mini/manifest.tsv`
(`mini_blood.txt` vs `mini_rust.txt`).

1. **cfg lossy-warning spacing (19 files, cosmetic).** Minimal input:
   bytes `FF 0A`. Only the `lossy` field differs; collapsing runs of
   spaces in the Rust line makes all 19 lines identical.
   - Blood: `…exactly; an edit touching a line … refused instead of mangling it`
   - Rust: `…exactly; an edit                  touching a line … refused instead of                  mangling it`
   (Rust `cfg.rs:1170` literal contains the space runs; the port
   normalized them. Fix is either side; Rust's looks like a
   line-continuation accident.)

2. **XML `&#0;` character reference (1 file, `xml_016`).** Minimal:
   `<r>&#0;</r>`. Both parse, same lossy warning, trivia refuses in
   both; DOM text differs: Blood resolves `&#0;` to a NUL character
   (render `<r>\0</r>`, hash `4214779399b63c04`), Rust keeps it
   literal (render `<r>&amp;#0;</r>`, hash `da31b3450d4daf45`).
   Blood's `resolve_ref` excludes surrogates/out-of-range but not
   XML-invalid scalars (0, other C0 controls, `FFFE`/`FFFF`).

3. **JSON lone surrogate accepted (1 file, `json_040`).** Minimal:
   `"\ud800"`. Blood: `lenient=true|trivia=true`, renders the input
   byte-exact. Rust (serde_json): `lenient=false|trivia=false`.
   Not documented in `json_trivia.blood` header or README.

No harness crashes; no missing verdicts on either side.
