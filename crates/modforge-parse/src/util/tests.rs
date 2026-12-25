//! Tests for `util` (split out of `util.rs` for readability).

use super::*;

#[test]
fn source_location_and_lowercase_cow() {
    assert_eq!(source_location("", "a/b.lua"), "a/b.lua");
    assert_eq!(source_location("Data.pak", "a/b.lua"), "Data.pak:a/b.lua");
    assert!(source_location_eq("", "a/b.lua", "a/b.lua"));
    assert!(source_location_eq(
        "Data.pak",
        "a/b.lua",
        "Data.pak:a/b.lua"
    ));
    assert!(!source_location_eq(
        "Data.pak",
        "a/b.lua",
        "Data.pak:a/c.lua"
    ));
    assert!(!source_location_eq("Data.pak", "a/b.lua", "a/b.lua"));
    assert!(matches!(
        lowercase_cow("already/lower.lua"),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(lowercase_cow("Scripts/A.lua"), "scripts/a.lua");
    assert_eq!(lowercase_cow("ČEŠTINA"), "čeština");
}

#[test]
fn same_path_spelling_and_canonical() {
    let dir = temp_dir("same-path");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    assert!(same_path(&file, &file));
    // Different spelling, same file.
    assert!(same_path(&dir.join("./a.txt"), &file));
    assert!(!same_path(&file, &dir.join("b.txt")));
    // Nonexistent: only exact spelling counts.
    assert!(same_path(&dir.join("nope"), &dir.join("nope")));
    assert!(!same_path(&dir.join("nope"), &file));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn contains_ignore_case_cases() {
    assert!(contains_ignore_case("LongSword_01", "sword"));
    assert!(contains_ignore_case("abc", ""));
    assert!(!contains_ignore_case("abc", "abcd"));
    assert!(!contains_ignore_case("abc", "d"));
    assert!(contains_ignore_case("Magyar", "MAGYAR"));
    assert!(contains_ignore_case("Čeština", "češ"));
    assert!(eq_ignore_case(
        "Libs/Tables/Item.XML",
        "libs/tables/item.xml"
    ));
    assert!(eq_ignore_case("Čeština", "ČEŠTINA"));
    assert!(!eq_ignore_case("abc", "abd"));
    assert!(!eq_ignore_case("abc", "abcd"));
    // Path suffix: `\` in the text counts as `/`.
    assert!(ends_with_path_suffix_ignore_case(
        "Libs\\Tables\\Item.XML",
        "tables/item.xml"
    ));
    assert!(ends_with_path_suffix_ignore_case("a/b.lua", "b.lua"));
    assert!(!ends_with_path_suffix_ignore_case("a/b.lua", "a\\b.lua"));
    assert!(!ends_with_path_suffix_ignore_case("a.lua", "longer/a.lua"));
    assert!(starts_with_ignore_case("Libs/Tables/x.xml", "libs/"));
    assert!(starts_with_ignore_case("data/x.pak", "DATA/"));
    assert!(!starts_with_ignore_case("Libs", "libs/"));
    assert!(!starts_with_ignore_case("xlibs/y", "libs/"));
    // Multi-byte text: byte compare, no char-boundary panic.
    assert!(!starts_with_ignore_case("Čeština", "c"));
}

#[test]
fn normalize_xml_keeps_existing_declaration_and_cdata_blanks() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<a><![CDATA[x\n\ny]]></a>";
    let out = normalize_xml(doc);
    assert_eq!(out.matches("<?xml").count(), 1, "{out}");
    assert!(out.contains("x\n\ny"), "CDATA blank line is content: {out}");
    // `/>` inside CDATA/comments is text, not a self-close.
    let out = normalize_xml("<a><![CDATA[x/>y]]><!-- c/>d --><b/></a>");
    assert!(out.contains("<![CDATA[x/>y]]>"), "{out}");
    assert!(out.contains("<!-- c/>d -->"), "{out}");
    assert!(out.contains("<b />"), "{out}");
    // Close-then-open on one line: the blank line after
    // is still CDATA content.
    let out = normalize_xml("<a><![CDATA[x]]><![CDATA[\n\ny]]></a>");
    assert!(out.contains("<![CDATA[\n\ny]]>"), "{out}");
    // Comment markers inside CDATA (and vice versa) open
    // nothing; blank lines in comments are kept too.
    let out = normalize_xml("<a><![CDATA[<!--\n\n]]></a><!-- x\n\ny -->");
    assert!(out.contains("<!--\n\n]]>"), "{out}");
    assert!(out.contains("<!-- x\n\ny -->"), "{out}");
}

#[test]
fn write_atomic_failure_leaves_no_temp_and_keeps_target() {
    // Fault injection: destination is a folder, and a
    // destination whose parent is a file. Both must error
    // without temp leftovers; an existing target file must
    // keep its bytes when the write fails before rename.
    let dir = temp_dir("write-atomic-fail");
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    std::fs::write(dir.join("folder/keep.txt"), b"keep").unwrap();
    write_atomic(&dir.join("folder"), b"x").unwrap_err();
    assert_eq!(
        std::fs::read(dir.join("folder/keep.txt")).unwrap(),
        b"keep",
        "folder target must not be moved aside or replaced"
    );
    assert!(!dir.join("folder.bak.tmp").exists(), "no aside left behind");
    std::fs::write(dir.join("blocker"), b"file").unwrap();
    write_atomic(&dir.join("blocker/inner.txt"), b"x").unwrap_err();
    let leftovers: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn helpers() {
    assert_eq!(stem_of("a/b/icon.dds"), "icon");
    assert_eq!(stem_of(".hidden"), ".hidden");
    assert_eq!(
        mod_xml_file("item__x.xml", "mymod", XmlFileNaming::ModSuffixed),
        "item__mymod.xml"
    );
    assert_eq!(
        mod_xml_file("item.xml", "mymod", XmlFileNaming::Base),
        "item.xml"
    );
    assert_eq!(
        mod_xml_file("item.XML", "mymod", XmlFileNaming::ModSuffixed),
        "item__mymod.xml"
    );
    assert_eq!(
        mod_xml_file("item__x.XML", "mymod", XmlFileNaming::Base),
        "item.xml"
    );
    assert_eq!(
        mod_xml_file("__x.xml", "mymod", XmlFileNaming::Base),
        "__x.xml"
    );
    assert_eq!(format_double(30.0), "30");
    assert_eq!(format_double(f64::NAN), "1");
    assert_eq!(format_double_java(25.0), "25.0");
    assert_eq!(unescape_xml("&amp;lt;"), "&lt;");
    assert_eq!(
        unescape_xml("a &amp; b &lt;c&gt; &quot;d&quot; it&apos;s&nbsp;e&#10;f&#13;g&#9;h"),
        "a & b <c> \"d\" it's e\nf\rg\th"
    );
    // Unknown entities, bare &, and partial entities verbatim;
    // decoded output is never rescanned.
    assert_eq!(
        unescape_xml("&unknown; & &am&amp; &amp"),
        "&unknown; & &am& &amp"
    );
    assert_eq!(unescape_xml("plain Čeština"), "plain Čeština");
    assert_eq!(
        cmp_ignore_ascii_case("Libs/Tables", "libs/tables"),
        std::cmp::Ordering::Equal
    );
    assert!(cmp_ignore_ascii_case("b", "A").is_gt());
    assert!(cmp_ignore_ascii_case("ab", "a").is_gt());
    let x = normalize_xml("<a b=\"x/>\"><c/></a>");
    assert!(x.contains("b=\"x/>\""), "{x}");
    assert!(x.contains("<c />"), "{x}");
    assert!(x.starts_with(XML_HEADER));
    assert_eq!(random_string(8).len(), 8);
}

#[test]
fn disk_space_precheck() {
    let dir = temp_dir("disk-space");
    assert!(available_space(&dir).is_some());
    // Nearest existing ancestor is queried for a missing path.
    assert!(available_space(&dir.join("no/such/dir")).is_some());
    ensure_disk_space(&dir, 0, "testing").unwrap();
    let err = ensure_disk_space(&dir, u64::MAX / 2, "testing")
        .unwrap_err()
        .to_string();
    assert!(err.contains("Not enough disk space"), "{err}");
    assert!(!err.contains("  "), "collapsed line continuation: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dir_usage_and_human_bytes() {
    let dir = temp_dir("usage");
    assert_eq!(dir_usage(&dir.join("missing")), (0, 0));
    std::fs::write(dir.join("a.bin"), [0u8; 100]).unwrap();
    std::fs::create_dir_all(dir.join("sub/deep")).unwrap();
    std::fs::write(dir.join("sub/b.bin"), [0u8; 23]).unwrap();
    std::fs::write(dir.join("sub/deep/c.bin"), [0u8; 1]).unwrap();
    assert_eq!(dir_usage(&dir), (124, 3));
    assert_eq!(human_bytes(0), "0 B");
    assert_eq!(human_bytes(512), "512 B");
    assert_eq!(human_bytes(1536), "1.5 KiB");
    assert_eq!(human_bytes(23 * 1024 * 1024), "23.0 MiB");
    assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn join_worker_propagates_panic() {
    let ok = std::thread::scope(|scope| join_worker(scope.spawn(|| 41 + 1)));
    assert_eq!(ok, 42);
    let panicked = std::panic::catch_unwind(|| {
        std::thread::scope(|scope| join_worker(scope.spawn(|| panic!("worker boom"))))
    });
    assert!(panicked.is_err(), "worker panic must not become a default");
}

#[test]
fn parallel_slots_order_skip_and_resume() {
    // Processing order is size order; results are slot order.
    let order = [2usize, 0, 3, 1];
    let out = parallel_slots(&order, usize::MAX, PanicPolicy::Skip, |slot| slot * 10);
    assert_eq!(out, [Some(0), Some(10), Some(20), Some(30)]);
    // Budget 1 runs inline, same result.
    let out = parallel_slots(&order, 1, PanicPolicy::Skip, |slot| slot * 10);
    assert_eq!(out, [Some(0), Some(10), Some(20), Some(30)]);
    // Skip: panicked slot is None, others intact.
    let out = parallel_slots(&order, usize::MAX, PanicPolicy::Skip, |slot| {
        assert!(slot != 1, "slot boom");
        slot
    });
    assert_eq!(out, [Some(0), None, Some(2), Some(3)]);
    // Empty order, empty result.
    assert!(parallel_slots::<usize>(&[], usize::MAX, PanicPolicy::Skip, |s| s).is_empty());
}

#[test]
#[should_panic(expected = "slot boom")]
fn parallel_slots_resume_propagates_panic() {
    let _ = parallel_slots(&[0usize, 1], usize::MAX, PanicPolicy::Resume, |slot| {
        assert!(slot != 1, "slot boom");
        slot
    });
}
