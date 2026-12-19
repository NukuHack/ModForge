#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may panic"
)]
//! Property/fuzz-style tests for the riskiest parsers: hand-rolled
//! deterministic pseudo-random generator with fixed seeds (no new
//! dependency, failures reproduce exactly). Invariants: parsers never
//! panic on arbitrary input, and parse -> render -> parse is stable.
//!
//! Deep-seed runs: `MODFORGE_FUZZ_ITERS` multiplies every loop count
//! and `MODFORGE_FUZZ_SEED` (decimal or `0x…`) is XORed into each
//! test's base seed. Defaults (unset) are exactly the plain-CI
//! behaviour; the nightly workflow sets 100x + a fresh seed daily
//! and logs both, so a failure reproduces with the same env vars.

use modforge_core::cfg::CfgDocument;
use modforge_core::lua::{completions, load_script_refs, syntax_problems};
use modforge_core::model::Attribute;
use modforge_core::services::scan_all_paks;
use modforge_core::tex::codec::decode_dds;
use modforge_core::xml;

/// Iteration multiplier from `MODFORGE_FUZZ_ITERS` (default 1,
/// clamped so a typo can't hang CI forever).
fn iters(base: usize) -> usize {
    static MULT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let mult = *MULT.get_or_init(|| {
        std::env::var("MODFORGE_FUZZ_ITERS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 1_000)
    });
    base.saturating_mul(mult)
}

/// Seed for one test: its fixed base, XORed with
/// `MODFORGE_FUZZ_SEED` when set (decimal or `0x…` hex).
fn seed(base: u64) -> u64 {
    static EXTRA: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let extra = *EXTRA.get_or_init(|| {
        let parsed = std::env::var("MODFORGE_FUZZ_SEED").ok().and_then(|v| {
            let v = v.trim();
            match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => v.parse::<u64>().ok(),
            }
        });
        if let Some(seed) = parsed {
            eprintln!("fuzz deep-seed run: MODFORGE_FUZZ_SEED={seed} (0x{seed:X})");
        }
        parsed.unwrap_or(0)
    });
    base ^ extra
}

/// xorshift64* — tiny, deterministic, good enough to shake parsers.
struct Rng(u64);

impl Rng {
    const fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    const fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let len = self.below(max);
        (0..len).map(|_| self.next() as u8).collect()
    }
    fn text(&mut self, alphabet: &[char], max: usize) -> String {
        let len = self.below(max);
        (0..len).map(|_| *self.pick(alphabet)).collect()
    }
}

/// Characters that stress every parser here: markup, quotes, comment
/// markers, escapes, separators, digits, and multi-byte unicode
/// (byte-index slicing bugs hide behind those).
const SOUP: &[char] = &[
    '<', '>', '/', '=', '"', '\'', '&', ';', '#', '-', '[', ']', '(', ')', '{', '}', ',', '.', ':',
    '\\', ' ', '\t', '\n', '\r', 'a', 'b', 'x', '0', '1', '9', '_', 'é', 'ř', '🦀', '\u{feff}',
    '\0',
];

#[test]
fn xml_random_input_never_panics_and_rerenders_stably() {
    let mut rng = Rng::new(seed(0xC0FF_EE01));
    for _ in 0..iters(4_000) {
        let node = match rng.below(3) {
            0 => xml::parse(&rng.bytes(256)),
            1 => xml::parse_str(&rng.text(SOUP, 256)),
            _ => {
                // Structured-ish soup: plausible tags, random innards.
                let inner = rng.text(SOUP, 128);
                xml::parse_str(&format!("<root a=\"{inner}\">{inner}</root>"))
            }
        };
        if let Some(node) = node {
            let rendered = node.render(0);
            let again = xml::parse_str(&rendered)
                .unwrap_or_else(|| panic!("rendered XML must reparse: {rendered:?}"));
            assert_eq!(again.render(0), rendered, "render must be a fixpoint");
            let _ = node.summary();
        }
    }
}

#[test]
fn xml_generated_documents_round_trip() {
    let mut rng = Rng::new(seed(0xC0FF_EE02));
    let tags = ["root", "item", "a-b", "x.y", "ns:tag"];
    let values = [
        "plain",
        "a & b",
        "<tag>",
        "\"quoted\"",
        "'apos'",
        "é🦀",
        "1.5",
        "",
        "  padded  ",
    ];
    for _ in 0..iters(500) {
        let mut node = xml::XmlNode::new(*rng.pick(&tags));
        for i in 0..rng.below(4) {
            node.attrs
                .push((format!("attr{i}"), rng.pick(&values).to_string()));
        }
        for _ in 0..rng.below(4) {
            let mut child = xml::XmlNode::new(*rng.pick(&tags));
            child.text = rng.pick(&values).to_string();
            node.children.push(child);
        }
        if node.children.is_empty() {
            node.text = rng.pick(&values).to_string();
        }
        let rendered = node.render(0);
        let back = xml::parse_str(&rendered).unwrap();
        assert_eq!(back.tag, node.tag);
        assert_eq!(back.attrs, node.attrs);
        assert_eq!(back.children.len(), node.children.len());
        assert_eq!(back.render(0), rendered);
    }
}

#[test]
fn cfg_random_lines_never_panic_and_rerender_stably() {
    let mut rng = Rng::new(seed(0xC0FF_EE03));
    let fragments = [
        "r_Width = 1920",
        "bind f5 \"save\"",
        "; comment",
        "// comment",
        "# comment",
        "-- comment",
        "/* block",
        "still block */",
        "wh_ui_ShowCompass=1 ; inline",
        "key",
        "key =",
        "= value",
        "\"quoted\"",
        "a=b=c",
        "é🦀 = ř",
        "",
        "   ",
        "sys_spec 3",
    ];
    for _ in 0..iters(2_000) {
        let text = if rng.below(2) == 0 {
            rng.text(SOUP, 512)
        } else {
            (0..rng.below(12))
                .map(|_| *rng.pick(&fragments))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let doc = CfgDocument::parse(&text);
        let rendered = doc.to_string();
        let again = CfgDocument::parse(&rendered);
        assert_eq!(
            again.to_string(),
            rendered,
            "cfg render must be a fixpoint for {text:?}"
        );
        // Analysis paths run over the same lines in the GUI.
        let _ = doc.summary();
        let _ = doc.analysis();
        let _ = doc.duplicate_groups();
        let _ = doc.get("r_width");
    }
}

#[test]
fn lua_random_text_never_panics() {
    let mut rng = Rng::new(seed(0xC0FF_EE04));
    let fragments = [
        "function f() end",
        "if x then",
        "Script.LoadScript(\"Scripts/Mods/a.lua\")",
        "LoadScript('b.lua')",
        "LoadScript(",
        "--[[ block",
        "]]",
        "\"unterminated",
        "'it\\'s'",
        "local t = {1,2}",
        "System.LogAlways(\"é🦀\")",
        "end end end",
    ];
    for _ in 0..iters(3_000) {
        let text = if rng.below(2) == 0 {
            rng.text(SOUP, 384)
        } else {
            (0..rng.below(10))
                .map(|_| *rng.pick(&fragments))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let _ = syntax_problems(&text);
        let _ = load_script_refs(&text);
        // Arbitrary cursor: past the end and mid-unicode included.
        let cursor = rng.below(text.len() + 16);
        let _ = completions(&text, cursor);
    }
}

#[test]
fn scan_classify_random_files_never_panics() {
    let mut rng = Rng::new(seed(0xC0FF_EE05));
    let dir = std::env::temp_dir().join(format!("modforge-fuzz-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exts = [
        "xml", "ent", "json", "lua", "cfg", "ini", "txt", "mtl", "ui", "manifest", "dds", "tbl",
        "bin", "XML", "weird", "",
    ];
    let mut count = 0;
    for i in 0..iters(240) {
        let ext = rng.pick(&exts);
        let name = if ext.is_empty() {
            format!("f{i}")
        } else {
            format!("f{i}.{ext}")
        };
        let data = match rng.below(3) {
            0 => rng.bytes(512),
            1 => rng.text(SOUP, 512).into_bytes(),
            _ => format!("<root>{}</root>", rng.text(SOUP, 128)).into_bytes(),
        };
        std::fs::write(dir.join(name), data).unwrap();
        count += 1;
    }
    let totals = scan_all_paks(&dir, &mut |_| {});
    assert_eq!(
        totals.parsed + totals.failed,
        count,
        "every file gets exactly one verdict"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn attribute_create_serialize_is_idempotent() {
    let mut rng = Rng::new(seed(0xC0FF_EE06));
    // Names include unicode and the suffixes inference keys on
    // (class/Names/List/enum-seeded): byte-slicing a name must not
    // panic on a multi-byte boundary.
    let names = [
        "Id",
        "Name",
        "buff_class_id",
        "EquipmentSlotNames",
        "SomeList",
        "WeaponClass",
        "buff_params",
        "ééééé",
        "🦀🦀class",
        "a",
        "",
        "x_class",
    ];
    let values = [
        "true",
        "false",
        "0",
        "1",
        "-3",
        "1.5",
        "1e10",
        "007",
        "+5",
        "NaN",
        "1 2 3",
        "collar head_hood",
        "a,b,c",
        "578c1e67-7c0f-4a9f-8f03-2735b6f81688",
        "é🦀 text",
        "",
        "  spaced  ",
        "strength+5,agility-2",
    ];
    for _ in 0..iters(3_000) {
        let name = rng.pick(&names);
        let raw: String = if rng.below(2) == 0 {
            rng.pick(&values).to_string()
        } else {
            rng.text(SOUP, 64)
        };
        let once = Attribute::create(name, &raw).serialize();
        let twice = Attribute::create(name, &once).serialize();
        assert_eq!(
            once, twice,
            "serialize must be a fixpoint for {name}={raw:?}"
        );
    }
}

#[test]
fn dds_random_and_truncated_never_panics() {
    let mut rng = Rng::new(seed(0xC0FF_EE07));
    for _ in 0..iters(3_000) {
        let mut data = match rng.below(3) {
            0 => rng.bytes(256),
            1 => {
                // DDS magic + random header: the interesting path.
                let mut d = b"DDS ".to_vec();
                d.extend(rng.bytes(252));
                d
            }
            _ => {
                // Plausible header fields, truncated payload.
                let mut d = vec![0u8; 128];
                d[0..4].copy_from_slice(b"DDS ");
                d[4..8].copy_from_slice(&124u32.to_le_bytes());
                d[12..16].copy_from_slice(&(rng.below(64) as u32).to_le_bytes());
                d[16..20].copy_from_slice(&(rng.below(64) as u32).to_le_bytes());
                d.truncate(rng.below(160));
                d
            }
        };
        if rng.below(4) == 0 && !data.is_empty() {
            let cut = rng.below(data.len());
            data.truncate(cut);
        }
        // Err is fine; panic / huge allocation is not.
        if let Ok(rgba) = decode_dds(&data) {
            assert_eq!(
                rgba.pixels.len(),
                rgba.width as usize * rgba.height as usize * 4
            );
        }
    }
}

// ── Archive / PAK / STORM / texture fuzz ─────────────────────────────
//
// Same seeded approach, wider surface: the extractors and readers
// that face downloaded mods. Invariants: never panic, never write
// outside the sandbox folder, never materialize a symlink, bounded
// output size for bounded input.

use std::path::{Path, PathBuf};

/// Fresh sandbox dir per test; caller removes it at the end.
fn sandbox(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("modforge-fuzz-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every path under `root` (files and dirs), symlinks not followed.
fn walk(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        out.push(path.clone());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&path, out);
        }
    }
}

/// Containment invariant shared by archive/texture tests: nothing
/// outside `root`, no symlinks anywhere, bounded total bytes.
fn assert_contained(root: &Path, max_total_bytes: u64) {
    let mut paths = Vec::new();
    walk(root, &mut paths);
    let mut total: u64 = 0;
    for path in &paths {
        assert!(
            path.starts_with(root),
            "escaped sandbox: {}",
            path.display()
        );
        let meta = std::fs::symlink_metadata(path).unwrap();
        assert!(
            !meta.file_type().is_symlink(),
            "symlink materialized: {}",
            path.display()
        );
        if meta.is_file() {
            total += meta.len();
        }
    }
    assert!(
        total <= max_total_bytes,
        "output {total} bytes exceeds bound {max_total_bytes}"
    );
}

/// Flip/truncate/extend a valid seed — reaches deeper parser states
/// than pure random bytes.
fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..=rng.below(8) {
        match rng.below(3) {
            0 if !data.is_empty() => {
                let i = rng.below(data.len());
                data[i] ^= 1 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let cut = rng.below(data.len());
                data.truncate(cut);
            }
            _ => data.extend(rng.bytes(64)),
        }
    }
    data
}

fn valid_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Minimal ustar archive with one regular file, built by hand so the
/// test needs no tar dev-dependency.
fn valid_tar(name: &str, data: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out.resize(out.len() + 1024, 0);
    out
}

/// Gzip wrapping stored (uncompressed) deflate blocks, by hand.
fn valid_gzip(data: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        !crc
    }
    let mut out = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 255];
    for (i, chunk) in data.chunks(65_535).enumerate() {
        let last = (i + 1) * 65_535 >= data.len();
        out.push(u8::from(last));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

#[test]
fn archive_random_and_mutated_never_panics_or_escapes() {
    let mut rng = Rng::new(seed(0xC0FF_EE08));
    let root = sandbox("archive");
    let manifest = b"<kcd_mod><info><modid>fuzz_mod</modid></info></kcd_mod>";
    let seeds: Vec<Vec<u8>> = vec![
        valid_zip(&[("mod.manifest", manifest), ("Data/x.txt", b"hello")]),
        valid_zip(&[("../evil/mod.manifest", manifest)]),
        valid_tar("mod.manifest", manifest),
        valid_gzip(&valid_tar("mod.manifest", manifest)),
        valid_gzip(b"single file contents"),
    ];
    let magics: &[&[u8]] = &[
        b"PK\x03\x04",
        b"PK\x05\x06",
        &[0x1F, 0x8B],
        &[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C],
        b"Rar!\x1A\x07\x00",
        b"Rar!\x1A\x07\x01\x00",
    ];
    for i in 0..iters(600) {
        // Fresh Mods/ per case so a placed mod can't mask an escape;
        // the archive itself sits beside it, inside the sandbox.
        let mods = root.join("Mods");
        let _ = std::fs::remove_dir_all(&mods);
        let data = match rng.below(3) {
            0 => {
                let mut d = rng.pick(magics).to_vec();
                d.extend(rng.bytes(2048));
                d
            }
            1 => {
                let seed = seeds[rng.below(seeds.len())].clone();
                mutate(&mut rng, &seed)
            }
            _ => rng.bytes(2048),
        };
        let archive = root.join(format!("case{i}.zip"));
        std::fs::write(&archive, &data).unwrap();
        // Ok or Err both fine; panic / escape / symlink is not.
        let _ = modforge_core::archive::install_archive(&archive, &mods);
        assert_contained(&root, 64 * 1024 * 1024);
        // Nothing may appear in the sandbox root besides the archive
        // and Mods/ (staging lives inside Mods/ and is cleaned up).
        for entry in std::fs::read_dir(&root).unwrap().flatten() {
            let name = entry.file_name();
            assert!(
                name == "Mods" || entry.path() == archive,
                "unexpected file in sandbox root: {name:?}"
            );
        }
        std::fs::remove_file(&archive).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pak_random_and_mutated_never_panics() {
    let mut rng = Rng::new(seed(0xC0FF_EE09));
    let root = sandbox("pak");
    let seed_path = root.join("seed.pak");
    modforge_core::pak::write_pak(
        &seed_path,
        &[
            ("Libs/Tables/a.xml".to_owned(), b"<root/>".to_vec()),
            ("Scripts/b.lua".to_owned(), vec![b'x'; 4096]),
            ("empty.txt".to_owned(), Vec::new()),
        ],
    )
    .unwrap();
    let seed = std::fs::read(&seed_path).unwrap();
    let case = root.join("case.pak");
    for _ in 0..iters(600) {
        let data = match rng.below(3) {
            0 => mutate(&mut rng, &seed),
            1 => {
                let mut d = b"PK\x03\x04".to_vec();
                d.extend(rng.bytes(2048));
                d
            }
            _ => rng.bytes(2048),
        };
        std::fs::write(&case, &data).unwrap();
        let _ = modforge_core::pak::is_zip_like(&case);
        if let Ok(entries) = modforge_core::pak::read_entries(&case) {
            let total: usize = entries.iter().map(|e| e.data.len()).sum();
            assert!(total <= 64 * 1024 * 1024, "pak expanded to {total}");
        }
        let _ = modforge_core::pak::entry_names(&case);
        let mut seen = 0usize;
        let _ = modforge_core::pak::read_entries_each(
            &case,
            |_| true,
            |_, result| {
                seen += 1;
                if let Some(Ok(data)) = result {
                    assert!(data.len() <= 64 * 1024 * 1024);
                }
            },
        );
        let (mapped, _skipped) = modforge_core::pak::map_entries_parallel(
            &case,
            |_| true,
            |name, data| (name.len(), data.len()),
        );
        assert!(mapped.len() <= seen.max(1) || seen == 0);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn storm_random_and_fragment_never_panics_and_rerenders_stably() {
    use modforge_core::storm::Storm;
    let mut rng = Rng::new(seed(0xC0FF_EE0A));
    let fragments = [
        "<storm category=\"combat\">",
        "</storm>",
        "<common><source path=\"a.xml\"/></common>",
        "<tasks><task name=\"t\"><source path=\"b.xml\"/>text</task></tasks>",
        "<customSelectors><sel id=\"1\"/></customSelectors>",
        "<customOperations><op/></customOperations>",
        "<rules><rule name=\"r\" comment=\"c\">",
        "<selectors><s attr=\"v\"/></selectors>",
        "<conditions><c/></conditions>",
        "<operations><o/></operations>",
        "<unknown><nested x=\"é🦀\"/></unknown>",
        "</rule></rules>",
        "<rule/>",
        "plain text",
        "<source>path/in/text.xml</source>",
    ];
    for _ in 0..iters(3_000) {
        let text = match rng.below(3) {
            0 => rng.text(SOUP, 384),
            1 => (0..rng.below(10))
                .map(|_| *rng.pick(&fragments))
                .collect::<Vec<_>>()
                .join(""),
            _ => format!(
                "<storm>{}</storm>",
                (0..rng.below(8))
                    .map(|_| *rng.pick(&fragments))
                    .collect::<Vec<_>>()
                    .join("")
            ),
        };
        let storm = Storm::parse_bytes(text.as_bytes());
        let rendered = storm.serialize();
        let again = Storm::parse_bytes(rendered.as_bytes());
        assert_eq!(
            again.serialize(),
            rendered,
            "storm serialize must be a fixpoint for {text:?}"
        );
        // Accessors the editor uses on every rule.
        for rule in &storm.rules {
            let _ = rule.name();
            let _ = rule.comment();
            let _ = rule.attr("mode");
        }
    }
}

#[test]
fn texture_random_and_mutated_never_panics_or_escapes() {
    use modforge_core::image::import_texture;
    use modforge_core::tex::convert::{convert, import, Options, Output};
    let mut rng = Rng::new(seed(0xC0FF_EE0B));
    let root = sandbox("texture");
    let out_dir = root.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    // Plausible headers, truncated/garbage bodies: claimed sizes
    // stay modest so a decoder bug shows as Err, not a real OOM.
    let png_header = |rng: &mut Rng| {
        let mut d = b"\x89PNG\r\n\x1A\n".to_vec();
        d.extend_from_slice(&13u32.to_be_bytes());
        d.extend_from_slice(b"IHDR");
        d.extend_from_slice(&(rng.below(4096) as u32).to_be_bytes());
        d.extend_from_slice(&(rng.below(4096) as u32).to_be_bytes());
        d.extend_from_slice(&[8, 6, 0, 0, 0]);
        d.extend(rng.bytes(256));
        d
    };
    let tiff_header = |rng: &mut Rng| {
        let mut d = if rng.below(2) == 0 {
            b"II*\0".to_vec()
        } else {
            b"MM\0*".to_vec()
        };
        d.extend(rng.bytes(512));
        d
    };
    // Valid DDS seed: mutations reach decode/encode paths that
    // random headers almost never do.
    let dds_seed = modforge_core::tex::codec::encode_dds(
        &[200u8; 16 * 16 * 4],
        16,
        16,
        modforge_core::tex::codec::Target::Bc3,
        true,
    )
    .unwrap();
    for i in 0..iters(500) {
        let (name, data) = match rng.below(5) {
            0 => ("fuzz_diff.dds", {
                let mut d = b"DDS ".to_vec();
                d.extend(rng.bytes(512));
                d
            }),
            1 => ("fuzz_diff.png", png_header(&mut rng)),
            2 => ("fuzz_diff.tif", tiff_header(&mut rng)),
            3 => ("fuzz_diff.png", rng.bytes(512)),
            _ => ("fuzz_diff.dds", mutate(&mut rng, &dds_seed)),
        };
        // In-memory import path (GUI icon/texture import).
        let result = import_texture(name, &data, None);
        if let Some(dds) = result.converted_dds() {
            assert!(dds.len() <= 64 * 1024 * 1024);
        }
        let _ = result.summary();
        // File convert/import paths, output pinned inside sandbox.
        let input = root.join(name);
        std::fs::write(&input, &data).unwrap();
        let opts = Options {
            output: Output::Dir(out_dir.clone()),
            ..Options::default()
        };
        let _ = convert(&input, &opts);
        let _ = import(&input, &opts);
        assert_contained(&root, 64 * 1024 * 1024);
        let _ = i;
        std::fs::remove_file(&input).unwrap();
        let _ = std::fs::remove_dir_all(&out_dir);
        std::fs::create_dir_all(&out_dir).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
}
