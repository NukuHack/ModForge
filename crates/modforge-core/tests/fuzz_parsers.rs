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

use modforge_core::cfg::CfgDocument;
use modforge_core::lua::{completions, load_script_refs, syntax_problems};
use modforge_core::model::Attribute;
use modforge_core::services::scan_all_paks;
use modforge_core::tex::codec::decode_dds;
use modforge_core::xml;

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
    let mut rng = Rng::new(0xC0FF_EE01);
    for _ in 0..4_000 {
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
    let mut rng = Rng::new(0xC0FF_EE02);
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
    for _ in 0..500 {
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
    let mut rng = Rng::new(0xC0FF_EE03);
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
    for _ in 0..2_000 {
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
    let mut rng = Rng::new(0xC0FF_EE04);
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
    for _ in 0..3_000 {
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
    let mut rng = Rng::new(0xC0FF_EE05);
    let dir = std::env::temp_dir().join(format!("modforge-fuzz-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exts = [
        "xml", "ent", "json", "lua", "cfg", "ini", "txt", "mtl", "ui", "manifest", "dds", "tbl",
        "bin", "XML", "weird", "",
    ];
    let mut count = 0;
    for i in 0..240 {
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
    let mut rng = Rng::new(0xC0FF_EE06);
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
    for _ in 0..3_000 {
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
    let mut rng = Rng::new(0xC0FF_EE07);
    for _ in 0..3_000 {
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
