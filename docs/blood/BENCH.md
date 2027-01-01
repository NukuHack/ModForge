# Blood port measurements (2027-01-01 ~19:06–19:21 CET)

Machine: sandbox VM, nproc=4, RAM 7.8 GiB. Blood 0.0.30.
Snapshot: copy of `modforge-parse-blood/` at 19:06 CET into
`work/bench/pkg/` (integrated package kept changing during the
marathon; numbers below are that snapshot). Load average during
measurements ranged 0.4–10.8 (other marathon agents) — wall times
are noisy, ranges given where repeated.

## Check / test

- `blood check` cold (fresh copy, no `.blood` cache): **18.2 s**
  wall (11.4 s user) at load ~8.8.
- `blood check` warm: **0.037–0.066 s**.
- `blood test` cold (fresh copy): **99.3 s** wall (32.7 s user),
  **340/340 passed**.
- `blood test` warm: **9.8 s** (111 executed, 229 cached, 340 passed).

## Library builds (release)

- `--emit staticlib`: **775 KiB**, 5.0 s first / 1.7 s repeat.
- `--emit cdylib`: **160 KiB**, 17.6 s.
- Caveat: library builds only include `@export`-reachable code.
  The cdylib exports only `mf_classify_mod_id` +
  `mf_parse_mod_order` (+ runtime) — the rest of the package is
  dead-code-eliminated, so these sizes/times say nothing about
  the full port. Staticlib is mostly Blood runtime.
- A release executable whose main uses cfg+xml+lua+pak
  (`bench_main.blood` in the bench copy): **1.1 MiB**,
  build 51.7 s wall / 22.8 s user at load ~3.5–5.8.

## Micro-benchmarks (Blood, release exe, `std.perf.now_ns`)

Workloads generated in-program; sinks verified identical to the
Rust comparison where applicable.

| Bench | Per op (range over runs) |
|---|---|
| cfg `CfgDocument.parse`+`render`, 10k lines (~427 KiB), x100 | 8.0–12.8 ms |
| cfg `parse_config`, same text, x100 | 4.4–9.3 ms |
| xml `parse`, 5,000,100 bytes / 46,502 rows, x20 | 211–332 ms (~15–24 MB/s) |
| lua `completions("System.Log", 10)`, x10,000 | 4–7 µs |
| pak `write_pak` 1,000 entries x 1 KiB (195 KiB pak, incl. read-back verify), x5 | 18.8–32.8 ms |
| pak `read_entries` same pak, x20 | 1.1–1.6 ms |

## Rust comparison (modforge-parse path dep, release opt-3)

Same generated inputs, same sinks. Dep tree cold build took
9m14s wall under contention (image/zip/etc.); bench exe 1.2 MiB.

| Bench | Rust per op | Blood per op |
|---|---|---|
| cfg doc parse + `to_string` render, 10k x100 | 14.0–29.0 ms | 8.0–12.8 ms |
| cfg `parse_config`, 10k x100 | 5.8–11.1 ms | 4.4–9.3 ms |
| xml `parse` 5 MB x20 | 107–199 ms | 211–332 ms |

Reading: cfg is comparable (Blood possibly faster; noise is
large), xml DOM parse is roughly 1.7–2.6x faster in Rust in
paired runs. Do not over-claim: sandbox CPU steal made wall
time >> user time in several runs.

## LOC census (snapshot)

- 92 `.blood` files, **96,445 LOC** total.
- Tests: 10,967 LOC. Generated `ui_strings_data.blood`: 36,496.
- **Non-test, excl. ui_strings_data: 48,982 LOC.**
- Rust covered estimate (GAP.md): crate 46,613 LOC total;
  tex blocked 4,125 (incl. 444 integration test), archive
  7z/rar slice ~300–500 of its 2,556. Snapshot has a file for
  every other module, so ~42k Rust LOC nominally covered
  (some via seam/stub files, e.g. `lua_pak_stub`,
  `storm_xml_seam`, `localization_*_seam` — completeness varies).
  Blood non-test LOC is ~15% above the Rust LOC it covers,
  mostly expanded data tables.
