//! Rust host proof: calls the Blood port of
//! `modforge-parse` through the C ABI in `ffi.blood`
//! and checks parity with the Rust original's cases.
//!
//! All `unsafe` is contained in `mod ffi` (ModForge's
//! workspace forbids it; a shipped shim would need the
//! same containment plus a crate-level allow). The rest
//! of this file is safe wrappers + assertions.

mod fixtures;

mod ffi {
    use std::ffi::c_void;

    /// The one callback shape (see ffi.blood header).
    pub type VisitFn = extern "C" fn(*mut c_void, u32, u64, *const u8, usize);

    extern "C" {
        pub fn mf_classify_mod_id(text: *const u8, len: usize) -> u32;
        pub fn mf_parse_mod_order(
            text: *const u8,
            len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u32;
        pub fn mf_cfg_render(text: *const u8, len: usize, out: *mut u8, out_len: usize) -> i64;
        pub fn mf_cfg_check(
            text: *const u8,
            len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u64;
        pub fn mf_tbl_inspect(
            data: *const u8,
            len: usize,
            out_slots: *mut u64,
            slots_len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u32;
        pub fn mf_pak_list(
            path: *const u8,
            len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u32;
        pub fn mf_pak_read_entry(
            path: *const u8,
            path_len: usize,
            inner: *const u8,
            inner_len: usize,
            out: *mut u8,
            out_len: usize,
        ) -> i64;
        pub fn mf_dds_info(
            data: *const u8,
            len: usize,
            out_slots: *mut u64,
            slots_len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u32;
        pub fn mf_dds_decode(
            data: *const u8,
            len: usize,
            mip: u32,
            out: *mut u8,
            out_len: usize,
            out_dims: *mut u64,
            dims_len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> i64;
        pub fn mf_archive_list(
            path: *const u8,
            len: usize,
            visit: VisitFn,
            context: *mut c_void,
        ) -> u32;
        pub fn blood_last_trap_code() -> i32;
        pub fn blood_last_trap_msg() -> *const std::ffi::c_char;
    }

    /// A trap inside an export returns a zero result;
    /// the result is only trustworthy when this is 0.
    /// Must run on the calling thread right after the
    /// call, before any other Blood call.
    pub fn assert_no_trap() {
        // SAFETY: plain runtime query, no pointers taken.
        let code = unsafe { blood_last_trap_code() };
        if code != 0 {
            // SAFETY: runtime-owned NUL-terminated message,
            // valid until the next Blood call on this thread.
            let msg = unsafe { std::ffi::CStr::from_ptr(blood_last_trap_msg()) }
                .to_string_lossy()
                .into_owned();
            panic!("blood trap {code}: {msg}");
        }
    }

    /// Collects `(kind, value, bytes)` callback items.
    #[derive(Default)]
    pub struct Items(pub Vec<(u32, u64, Vec<u8>)>);

    pub extern "C" fn collect(
        context: *mut c_void,
        kind: u32,
        value: u64,
        ptr: *const u8,
        len: usize,
    ) {
        // SAFETY: context is the `&mut Items` the wrapper
        // passed; ptr/len describe Blood-owned bytes valid
        // for this callback call, copied out here.
        let items = unsafe { &mut *(context as *mut Items) };
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        items.0.push((kind, value, bytes.to_vec()));
    }

    pub fn context(items: &mut Items) -> *mut c_void {
        items as *mut Items as *mut c_void
    }

    /// Two-call caller-buffer pattern: size, then fill.
    /// `call` writes into the buffer and returns the
    /// needed length or a negative error code.
    pub fn buffered(mut call: impl FnMut(*mut u8, usize) -> i64) -> Result<Vec<u8>, i64> {
        let needed = call(std::ptr::null_mut(), 0);
        if needed < 0 {
            return Err(needed);
        }
        let mut out = vec![0u8; needed as usize];
        let again = call(out.as_mut_ptr(), out.len());
        assert_eq!(again, needed, "needed length changed between calls");
        Ok(out)
    }
}

use ffi::Items;

// ── Safe wrappers ───────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum ModIdShape {
    Preferred,
    Digits,
    Invalid,
}

fn classify_mod_id(id: &str) -> ModIdShape {
    // SAFETY: id is a valid slice for the call's duration.
    let code = unsafe { ffi::mf_classify_mod_id(id.as_ptr(), id.len()) };
    ffi::assert_no_trap();
    match code {
        0 => ModIdShape::Preferred,
        1 => ModIdShape::Digits,
        _ => ModIdShape::Invalid,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ModOrder {
    entries: Vec<String>,
    warnings: Vec<String>,
}

fn parse_mod_order(text: &str) -> ModOrder {
    let mut items = Items::default();
    // SAFETY: text valid for the call; context points to
    // `items`, which outlives the call.
    let rc = unsafe {
        ffi::mf_parse_mod_order(
            text.as_ptr(),
            text.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    assert_eq!(rc, 0, "mf_parse_mod_order rc");
    let mut out = ModOrder::default();
    for (kind, _, bytes) in items.0 {
        let text = String::from_utf8(bytes).unwrap();
        match kind {
            0 => out.entries.push(text),
            _ => out.warnings.push(text),
        }
    }
    out
}

fn cfg_render(text: &[u8]) -> Vec<u8> {
    ffi::buffered(|out, out_len| {
        // SAFETY: text valid for the call; out/out_len are
        // the buffer `buffered` owns (null+0 to size).
        let rc = unsafe { ffi::mf_cfg_render(text.as_ptr(), text.len(), out, out_len) };
        ffi::assert_no_trap();
        rc
    })
    .expect("mf_cfg_render")
}

/// (syntax problems, invalid-comment warnings)
fn cfg_check(text: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut items = Items::default();
    // SAFETY: as parse_mod_order.
    let count = unsafe {
        ffi::mf_cfg_check(
            text.as_ptr(),
            text.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    assert_eq!(count as usize, items.0.len());
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    for (kind, _, bytes) in items.0 {
        let text = String::from_utf8(bytes).unwrap();
        match kind {
            0 => problems.push(text),
            _ => warnings.push(text),
        }
    }
    (problems, warnings)
}

#[derive(Debug, PartialEq, Eq)]
struct TblInfo {
    version: u64,
    schema_hash: u64,
    table_version: u64,
    row_count: u64,
    row_size: Option<u64>,
    strings: Vec<String>,
    duplicate_strings: u64,
}

/// Err((code, detail, message)) — codes per ffi.blood.
fn tbl_inspect(data: &[u8]) -> Result<TblInfo, (u32, u64, String)> {
    let mut slots = [0u64; 8];
    let mut items = Items::default();
    // SAFETY: data/slots valid for the call; context as above.
    let rc = unsafe {
        ffi::mf_tbl_inspect(
            data.as_ptr(),
            data.len(),
            slots.as_mut_ptr(),
            slots.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    if rc != 0 {
        let message = items
            .0
            .into_iter()
            .find(|(kind, _, _)| *kind == 1)
            .map(|(_, _, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        return Err((rc, slots[7], message));
    }
    let strings = items
        .0
        .into_iter()
        .filter(|(kind, _, _)| *kind == 0)
        .map(|(_, _, bytes)| String::from_utf8(bytes).unwrap())
        .collect();
    Ok(TblInfo {
        version: slots[0],
        schema_hash: slots[1],
        table_version: slots[2],
        row_count: slots[3],
        row_size: (slots[4] != u64::MAX).then_some(slots[4]),
        strings,
        duplicate_strings: slots[6],
    })
}

/// (inner path, uncompressed size) per entry.
fn pak_list(path: &str) -> Result<Vec<(String, u64)>, String> {
    let mut items = Items::default();
    // SAFETY: as parse_mod_order.
    let rc = unsafe {
        ffi::mf_pak_list(
            path.as_ptr(),
            path.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    if rc != 0 {
        let message = items
            .0
            .into_iter()
            .find(|(kind, _, _)| *kind == 1)
            .map(|(_, _, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| format!("mf_pak_list rc {rc}"));
        return Err(message);
    }
    Ok(items
        .0
        .into_iter()
        .map(|(_, size, bytes)| (String::from_utf8(bytes).unwrap(), size))
        .collect())
}

/// Err codes: -1 no such entry, -2 non-UTF8, -3 pak/IO.
fn pak_read_entry(path: &str, inner: &str) -> Result<Vec<u8>, i64> {
    ffi::buffered(|out, out_len| {
        // SAFETY: path/inner valid for the call; out is
        // `buffered`'s buffer (null+0 to size).
        let rc = unsafe {
            ffi::mf_pak_read_entry(
                path.as_ptr(),
                path.len(),
                inner.as_ptr(),
                inner.len(),
                out,
                out_len,
            )
        };
        ffi::assert_no_trap();
        rc
    })
}


#[derive(Debug, PartialEq, Eq)]
struct DdsInfo {
    label: String,
    width: u64,
    height: u64,
    mips: u64,
    srgb: bool,
    has_alpha: bool,
    bc: u64,
    header_len: u64,
    plain_chain: bool,
}

/// Err(message) — the kind-1 visit.
fn dds_info(data: &[u8]) -> Result<DdsInfo, String> {
    let mut slots = [0u64; 8];
    let mut items = Items::default();
    // SAFETY: data/slots valid for the call; context as above.
    let rc = unsafe {
        ffi::mf_dds_info(
            data.as_ptr(),
            data.len(),
            slots.as_mut_ptr(),
            slots.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    if rc != 0 {
        let message = items
            .0
            .into_iter()
            .find(|(kind, _, _)| *kind == 1)
            .map(|(_, _, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| format!("mf_dds_info rc {rc}"));
        return Err(message);
    }
    let label = items
        .0
        .into_iter()
        .find(|(kind, _, _)| *kind == 0)
        .map(|(_, _, bytes)| String::from_utf8(bytes).unwrap())
        .unwrap_or_default();
    Ok(DdsInfo {
        label,
        width: slots[0],
        height: slots[1],
        mips: slots[2],
        srgb: slots[3] != 0,
        has_alpha: slots[4] != 0,
        bc: slots[5],
        header_len: slots[6],
        plain_chain: slots[7] != 0,
    })
}

/// (width, height, RGBA8 pixels) for one mip level.
/// Err(message) — the kind-1 visit.
fn dds_decode(data: &[u8], mip: u32) -> Result<(u64, u64, Vec<u8>), String> {
    let mut dims = [0u64; 2];
    let mut items = Items::default();
    let pixels = ffi::buffered(|out, out_len| {
        // SAFETY: data/dims valid for the call; out is
        // `buffered`'s buffer (null+0 to size); context
        // points to `items`, which outlives the call.
        let rc = unsafe {
            ffi::mf_dds_decode(
                data.as_ptr(),
                data.len(),
                mip,
                out,
                out_len,
                dims.as_mut_ptr(),
                dims.len(),
                ffi::collect,
                ffi::context(&mut items),
            )
        };
        ffi::assert_no_trap();
        rc
    });
    match pixels {
        Ok(pixels) => Ok((dims[0], dims[1], pixels)),
        Err(_) => Err(items
            .0
            .into_iter()
            .find(|(kind, _, _)| *kind == 1)
            .map(|(_, _, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| "mf_dds_decode failed".to_string())),
    }
}

/// (entry name, declared uncompressed size) per entry.
/// Err((code, message)) — codes per ffi.blood.
fn archive_list(path: &str) -> Result<Vec<(String, u64)>, (u32, String)> {
    let mut items = Items::default();
    // SAFETY: as parse_mod_order.
    let rc = unsafe {
        ffi::mf_archive_list(
            path.as_ptr(),
            path.len(),
            ffi::collect,
            ffi::context(&mut items),
        )
    };
    ffi::assert_no_trap();
    if rc != 0 {
        let message = items
            .0
            .into_iter()
            .find(|(kind, _, _)| *kind == 1)
            .map(|(_, _, bytes)| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| format!("mf_archive_list rc {rc}"));
        return Err((rc, message));
    }
    Ok(items
        .0
        .into_iter()
        .map(|(_, size, bytes)| (String::from_utf8(bytes).unwrap(), size))
        .collect())
}

// ── Fixtures ────────────────────────────────────────────────────────────

fn tbl_fixture() -> Vec<u8> {
    let blob = b"alpha\0beta\0";
    let mut data = Vec::new();
    data.extend_from_slice(&3u32.to_le_bytes()); // version
    data.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes()); // schema hash
    data.extend_from_slice(&7u32.to_le_bytes()); // table version
    data.extend_from_slice(&2u32.to_le_bytes()); // row count
    data.extend_from_slice(&(blob.len() as u32).to_le_bytes()); // blob bytes
    data.extend_from_slice(&2u32.to_le_bytes()); // string count
    data.extend_from_slice(&[0u8; 8]); // 2 rows x 4 bytes
    data.extend_from_slice(blob);
    data
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Minimal stored (method 0) zip: enough for pak list/read.
fn zip_fixture(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        // Local header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // Central header.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

// ── Parity checks ───────────────────────────────────────────────────────

fn main() {
    // mods (original proof, unchanged cases).
    assert_eq!(classify_mod_id("fast_forward"), ModIdShape::Preferred);
    assert_eq!(classify_mod_id("zfast_forward_r3"), ModIdShape::Digits);
    assert_eq!(classify_mod_id("2mod"), ModIdShape::Invalid);
    assert_eq!(classify_mod_id(""), ModIdShape::Invalid);
    let parsed = parse_mod_order(
        "\u{feff}# load order\nmod_b\n\nFolder Name # inline comment\n\
         mod_a#tight comment\nMOD_B\n;; disabled_mod\nmod_c ;; trailing\n",
    );
    assert_eq!(parsed.entries, ["mod_b", "Folder Name", "mod_a", "mod_c"]);
    assert!(parsed
        .warnings
        .iter()
        .any(|w| w.contains("duplicate") && w.contains("MOD_B")));
    assert!(parsed
        .warnings
        .iter()
        .any(|w| w.contains(";; comments") && w.contains("not verified")));
    let plain = parse_mod_order("# only\nmod_a\n\nmod_b # note\n");
    assert_eq!(plain.entries, ["mod_a", "mod_b"]);
    assert!(plain.warnings.is_empty());
    assert_eq!(parse_mod_order(""), ModOrder::default());
    assert_eq!(parse_mod_order("mod_a\r\n;mod_b\r\n").entries, ["mod_a", ";mod_b"]);
    println!("mods: OK");

    // cfg render: invalid markers rewritten, rest byte-exact.
    let rendered = cfg_render(b"// header\r\nkey = 1 // note\r\n# tail\r\n");
    assert_eq!(rendered, b"; header\r\nkey = 1 ; note\r\n; tail\r\n");
    let valid = b"; header\r\nkey = 1 ; note\r\n";
    assert_eq!(cfg_render(valid), valid);
    // Non-UTF8 legacy bytes survive an unedited render.
    let legacy = b"; caf\xe9\nfoo = 1\n";
    assert_eq!(cfg_render(legacy), legacy);
    println!("cfg_render: OK");

    // cfg check: problems and warnings separated.
    let (problems, warnings) = cfg_check(b"bind f1\nname = \"unterminated\n// note\nkey = 1\n");
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("incomplete bind"), "{problems:?}");
    assert!(problems[1].contains("unmatched double quote"), "{problems:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("'//' comments are not valid"), "{warnings:?}");
    let (problems, warnings) = cfg_check(b"; note\nr_VSync=1 ; vsync\nbind f1 \"cmd\"\n");
    assert!(problems.is_empty() && warnings.is_empty());
    println!("cfg_check: OK");

    // tbl inspect: header slots + string table, then errors.
    let info = tbl_inspect(&tbl_fixture()).unwrap();
    assert_eq!(
        info,
        TblInfo {
            version: 3,
            schema_hash: 0x1122_3344_5566_7788,
            table_version: 7,
            row_count: 2,
            row_size: Some(4),
            strings: vec!["alpha".to_string(), "beta".to_string()],
            duplicate_strings: 0,
        }
    );
    let (code, _, message) = tbl_inspect(&[]).unwrap_err();
    assert_eq!(code, 1);
    assert!(message.contains("empty file"), "{message}");
    let (code, detail, _) = tbl_inspect(&[0u8; 10]).unwrap_err();
    assert_eq!((code, detail), (2, 10));
    let mut bad_version = tbl_fixture();
    bad_version[0] = 4;
    let (code, detail, message) = tbl_inspect(&bad_version).unwrap_err();
    assert_eq!((code, detail), (3, 4));
    assert!(message.contains("format version 4"), "{message}");
    println!("tbl_inspect: OK");

    // pak list + read entry against a real file on disk.
    let pak_path = std::env::temp_dir().join("mf-ffi-host-test.pak");
    let pak_bytes = zip_fixture(&[
        ("Data/buff__test.xml", b"<database/>"),
        ("Scripts/Mods/test.lua", b"print('hi')\n"),
    ]);
    std::fs::write(&pak_path, &pak_bytes).unwrap();
    let pak_str = pak_path.to_str().unwrap();
    let entries = pak_list(pak_str).unwrap();
    assert_eq!(
        entries,
        [
            ("Data/buff__test.xml".to_string(), 11),
            ("Scripts/Mods/test.lua".to_string(), 12),
        ]
    );
    assert_eq!(
        pak_read_entry(pak_str, "scripts/mods/TEST.lua").unwrap(),
        b"print('hi')\n"
    );
    assert_eq!(pak_read_entry(pak_str, "nope.txt"), Err(-1));
    let missing = pak_list("/nonexistent/definitely-not-here.pak").unwrap_err();
    assert!(!missing.is_empty());
    std::fs::remove_file(&pak_path).unwrap();
    println!("pak_list/pak_read_entry: OK (missing-pak error: {missing})");


    // dds info + decode against an embedded BC3 fixture.
    let info = dds_info(fixtures::DDS_BC3_SRGB).unwrap();
    assert_eq!(
        info,
        DdsInfo {
            label: "BC3 sRGB".to_string(),
            width: 8,
            height: 8,
            mips: 2,
            srgb: true,
            has_alpha: true,
            bc: 3,
            header_len: 148,
            plain_chain: true,
        }
    );
    let (width, height, pixels) = dds_decode(fixtures::DDS_BC3_SRGB, 0).unwrap();
    assert_eq!((width, height), (8, 8));
    assert_eq!(pixels.len(), 8 * 8 * 4);
    assert!(pixels.chunks_exact(4).all(|px| px == [255, 0, 0, 255]));
    let (width, height, pixels) = dds_decode(fixtures::DDS_BC3_SRGB, 1).unwrap();
    assert_eq!((width, height), (4, 4));
    assert!(pixels.chunks_exact(4).all(|px| px == [0, 255, 0, 128]));
    let message = dds_decode(fixtures::DDS_BC3_SRGB, 2).unwrap_err();
    assert!(message.contains("mip 2 out of range"), "{message}");
    let message = dds_info(b"not a dds").unwrap_err();
    assert!(message.contains("invalid DDS header"), "{message}");
    let message = dds_decode(b"not a dds", 0).unwrap_err();
    assert!(message.contains("invalid DDS header"), "{message}");
    println!("dds_info/dds_decode: OK");

    // archive list: zip, 7z and tar.gz censuses, then
    // the unsupported/unknown/missing refusals.
    let zip_path = std::env::temp_dir().join("mf-ffi-host-test.zip");
    std::fs::write(&zip_path, &pak_bytes).unwrap();
    let entries = archive_list(zip_path.to_str().unwrap()).unwrap();
    assert_eq!(
        entries,
        [
            ("Data/buff__test.xml".to_string(), 11),
            ("Scripts/Mods/test.lua".to_string(), 12),
        ]
    );
    std::fs::remove_file(&zip_path).unwrap();

    let sevenz_path = std::env::temp_dir().join("mf-ffi-host-test.7z");
    std::fs::write(&sevenz_path, fixtures::SEVENZ_LZMA1_SOLID).unwrap();
    let entries = archive_list(sevenz_path.to_str().unwrap()).unwrap();
    assert_eq!(
        entries,
        [
            ("a/hello.txt".to_string(), 680),
            ("a/data.bin".to_string(), 2048),
        ]
    );
    std::fs::remove_file(&sevenz_path).unwrap();

    let targz_path = std::env::temp_dir().join("mf-ffi-host-test.tar.gz");
    std::fs::write(&targz_path, fixtures::TAR_GZ).unwrap();
    let entries = archive_list(targz_path.to_str().unwrap()).unwrap();
    assert_eq!(
        entries,
        [
            ("cool_mod/hello.txt".to_string(), 10),
            ("cool_mod/mod.manifest".to_string(), 10),
        ]
    );
    std::fs::remove_file(&targz_path).unwrap();

    let rar_path = std::env::temp_dir().join("mf-ffi-host-test.rar");
    std::fs::write(&rar_path, b"Rar!\x1a\x07\x01\x00junk").unwrap();
    let (code, message) = archive_list(rar_path.to_str().unwrap()).unwrap_err();
    assert_eq!(code, 3);
    assert!(message.contains("no RAR decoder"), "{message}");
    std::fs::remove_file(&rar_path).unwrap();

    let unknown_path = std::env::temp_dir().join("mf-ffi-host-test.bin");
    std::fs::write(&unknown_path, b"definitely not an archive").unwrap();
    let (code, message) = archive_list(unknown_path.to_str().unwrap()).unwrap_err();
    assert_eq!(code, 3);
    assert!(message.contains("Unsupported or corrupt archive"), "{message}");
    std::fs::remove_file(&unknown_path).unwrap();

    let (code, message) = archive_list("/nonexistent/definitely-not-here.zip").unwrap_err();
    assert_eq!(code, 1);
    assert!(!message.is_empty());
    println!("archive_list: OK (missing-archive error: {message})");

    println!("rust-host: Blood C-ABI parity OK (mods, cfg, tbl, pak, dds, archive)");
}
