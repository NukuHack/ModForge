//! String/number helpers (legacy formatting quirks kept where noted).

use crate::error::Result;
use std::fmt::Write as _;
use std::path::Path;

/// FxHash collections for short-key hot pools (interning, dedup,
/// relation ids): SipHash's DoS resistance buys nothing for local
/// game data and costs most on exactly these keys.
pub type FastMap<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;
pub type FastSet<T> = std::collections::HashSet<T, rustc_hash::FxBuildHasher>;
pub type FastIndexMap<K, V> = indexmap::IndexMap<K, V, rustc_hash::FxBuildHasher>;
pub type FastIndexSet<T> = indexmap::IndexSet<T, rustc_hash::FxBuildHasher>;

/// Same file by spelling or by canonical path (symlinks,
/// `.`/`..`, case-variant folders on case-insensitive
/// filesystems). Exact spelling short-circuits: no syscall.
/// One home — export and tex each had a copy, and the tex
/// copy canonicalized even for identical spellings.
#[must_use]
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

/// Path as a slash-separated string (inner/pak-relative
/// form on every OS). The one home for the
/// `to_string_lossy().replace('\\', "/")` idiom that was
/// open-coded at dozens of call sites.
#[must_use]
pub fn slash_path(path: impl AsRef<Path>) -> String {
    path.as_ref().to_string_lossy().replace('\\', "/")
}

/// `path` relative to `root`, slash-separated; `None` when
/// `path` is not under `root`.
#[must_use]
pub fn rel_slash(path: &Path, root: &Path) -> Option<String> {
    path.strip_prefix(root).ok().map(slash_path)
}

/// Membership in a sorted known-shape table (the `KNOWN_*`
/// registries are kept sorted; module tests assert it).
/// Linear `contains` over e.g. the 306-entry public-params
/// table ran per attribute per material at collect time.
#[must_use]
pub(crate) fn sorted_contains(sorted: &[&str], value: &str) -> bool {
    // Small tables: linear scan beats binary-search branch
    // mispredicts (measured on the 13-entry prefab table);
    // large ones (306 public params) need the search.
    if sorted.len() <= 16 {
        sorted.contains(&value)
    } else {
        sorted.binary_search(&value).is_ok()
    }
}

/// Dedup-before-format set for `novel_shapes()` reports.
/// A shape is a static template (`"unknown element <{}> in
/// Object"`) plus borrowed names; repeats are recognised
/// against a small seen-cache by template identity + name
/// equality, so the ten-thousandth repeat of an unknown
/// element costs a few pointer/string compares instead of
/// a `format!` allocation into a `BTreeSet`. Only a first
/// occurrence is formatted. When distinct shapes overflow
/// the cache, later shapes format-and-insert directly
/// (the old behaviour) — output is the same sorted,
/// deduplicated `Vec<String>` either way.
///
/// A wide borrowed key in a hash/tree set was tried first
/// and measured ~70x slower than this on a synthetic
/// 20k-object prefab (73 ms vs ~1 ms per call): the
/// 113-byte key copy/compare dominates at this scale.
#[derive(Default)]
pub(crate) struct ShapeSet<'a> {
    seen: Vec<(&'static str, [&'a str; 3], bool)>,
    out: std::collections::BTreeSet<String>,
}

impl<'a> ShapeSet<'a> {
    /// Distinct shapes kept in the seen-cache; real reports
    /// have a handful, and overflow degrades gracefully.
    const CACHE: usize = 64;

    pub(crate) fn new() -> Self {
        Self::default()
    }
    #[inline(always)]
    fn add_shape(&mut self, template: &'static str, names: [&'a str; 3], quote_first: bool) {
        // Template identity first: most cache entries are
        // other templates and die on the pointer compare.
        // Same text from another literal is a cache miss,
        // never a wrong hit — the formatted set dedups.
        for (t, n, q) in &self.seen {
            if std::ptr::eq(*t, template)
                && *q == quote_first
                && n[0] == names[0]
                && n[1] == names[1]
                && n[2] == names[2]
            {
                return;
            }
        }
        self.add_shape_miss(template, names, quote_first);
    }
    #[cold]
    fn add_shape_miss(&mut self, template: &'static str, names: [&'a str; 3], quote_first: bool) {
        if self.seen.len() < Self::CACHE {
            self.seen.push((template, names, quote_first));
        }
        let mut text = String::with_capacity(
            template.len() + names.iter().map(|n| n.len()).sum::<usize>() + 2,
        );
        let mut segments = template.split("{}");
        if let Some(first) = segments.next() {
            text.push_str(first);
        }
        for (i, segment) in segments.enumerate() {
            if let Some(name) = names.get(i) {
                if quote_first && i == 0 {
                    let _ = write!(text, "{name:?}");
                } else {
                    text.push_str(name);
                }
            }
            text.push_str(segment);
        }
        self.out.insert(text);
    }
    /// One `{}` in `template`.
    #[inline(always)]
    pub(crate) fn add(&mut self, template: &'static str, a: &'a str) {
        self.add_shape(template, [a, "", ""], false);
    }
    /// Two `{}` in `template`.
    #[inline(always)]
    pub(crate) fn add2(&mut self, template: &'static str, a: &'a str, b: &'a str) {
        self.add_shape(template, [a, b, ""], false);
    }
    /// Three `{}` in `template`.
    #[inline(always)]
    pub(crate) fn add3(&mut self, template: &'static str, a: &'a str, b: &'a str, c: &'a str) {
        self.add_shape(template, [a, b, c], false);
    }
    /// One `{}` in `template`, Debug-quoted — as the old
    /// `format!("Shader {shader:?}")` shapes were.
    #[inline(always)]
    pub(crate) fn add_quoted(&mut self, template: &'static str, a: &'a str) {
        self.add_shape(template, [a, "", ""], true);
    }
    #[inline(always)]
    pub(crate) fn add_const(&mut self, text: &'static str) {
        self.add_shape(text, ["", "", ""], false);
    }
    /// Rare shapes whose text is not borrowed names (a
    /// joined param list); formatted by the caller.
    pub(crate) fn add_owned(&mut self, text: String) {
        self.out.insert(text);
    }
    #[must_use]
    pub(crate) fn finish(self) -> Vec<String> {
        self.out.into_iter().collect()
    }
}

/// Join a scoped worker, propagating its panic. The
/// `join().unwrap_or_default()` idiom silently dropped a
/// panicked chunk's whole share of the work (items, index
/// rows, relation entries) and reported a clean partial
/// result; a worker panic is a bug and must surface — job
/// runners already turn it into a failure message. Sites
/// that can count the loss (collectors with a skipped
/// count) keep counting instead.
#[must_use]
pub fn join_worker<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    match handle.join() {
        Ok(value) => value,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// What a panicking slot does to the batch. Sites differ
/// deliberately: item loading resumes (a parser panic is a
/// bug to surface), collectors count the slot skipped (a
/// partial index with an honest count beats a crash).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanicPolicy {
    Resume,
    Skip,
}

/// Work-stealing parallel map over slots: `order` is the
/// processing order (largest first, say), results come back
/// indexed by slot, so output order is deterministic
/// whatever the completion order. `budget` caps workers
/// (nested pools share the core budget); one worker runs
/// inline. A panicking slot yields `None` under
/// [`PanicPolicy::Skip`] — callers count/report it, never
/// silently partial — and resumes under
/// [`PanicPolicy::Resume`]. The one home for the
/// atomic-counter + scoped-worker scaffolding that pak
/// collect, file indexing, item loading and tex batch
/// conversion each hand-rolled.
pub fn parallel_slots<R: Send>(
    order: &[usize],
    budget: usize,
    policy: PanicPolicy,
    f: impl Fn(usize) -> R + Sync,
) -> Vec<Option<R>> {
    let n = order.iter().max().map_or(0, |max| max + 1);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(budget.max(1))
        .min(order.len().max(1));
    let run = |slot: usize| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(slot)));
    if threads <= 1 {
        let mut out: Vec<Option<R>> = (0..n).map(|_| None).collect();
        for &slot in order {
            match run(slot) {
                Ok(value) => out[slot] = Some(value),
                Err(payload) if policy == PanicPolicy::Resume => {
                    std::panic::resume_unwind(payload);
                }
                Err(_) => {}
            }
        }
        return out;
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let panic_payload: std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>> =
        std::sync::Mutex::new(None);
    let partials: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let pos = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&slot) = order.get(pos) else {
                            break;
                        };
                        match run(slot) {
                            Ok(value) => mine.push((slot, value)),
                            Err(payload) => {
                                if policy == PanicPolicy::Resume {
                                    let mut held = panic_payload
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    if held.is_none() {
                                        *held = Some(payload);
                                    }
                                }
                            }
                        }
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    if let Some(payload) = panic_payload
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        std::panic::resume_unwind(payload);
    }
    let mut out: Vec<Option<R>> = (0..n).map(|_| None).collect();
    for (slot, value) in partials.into_iter().flatten() {
        out[slot] = Some(value);
    }
    out
}

/// FNV-1a 64: one home for the pak fingerprint, entry hashes
/// and GUI cache keys (was copied in pak.rs and widgets.rs).
#[must_use]
pub fn fnv1a(data: &[u8]) -> u64 {
    fnv1a_update(0xcbf2_9ce4_8422_2325, data)
}

#[must_use]
pub fn fnv1a_update(mut hash: u64, data: &[u8]) -> u64 {
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Streamed content identity: byte length + FNV-1a hash.
/// One struct instead of `(len, hash)` / `(hash, size)`
/// tuples whose opposite orders invited silent swaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    pub len: u64,
    pub hash: u64,
}

impl Fingerprint {
    #[must_use]
    pub fn of_bytes(data: &[u8]) -> Self {
        Self {
            len: data.len() as u64,
            hash: fnv1a(data),
        }
    }
}

/// Fingerprint a reader streamed in chunks: sources can be
/// gigabytes and must not be read whole just to compare.
pub fn fingerprint_reader(reader: &mut impl std::io::Read) -> std::io::Result<Fingerprint> {
    let mut hash = fnv1a(&[]);
    let mut len = 0u64;
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hash = fnv1a_update(hash, &buf[..n]);
    }
    Ok(Fingerprint { len, hash })
}

pub fn hash_file(path: &Path) -> Result<Fingerprint> {
    Ok(fingerprint_reader(&mut std::fs::File::open(path)?)?)
}

/// US-ASCII encode like the Java transformer: non-ASCII -> numeric entities.
#[must_use]
pub fn to_us_ascii(xml: &str) -> std::borrow::Cow<'_, str> {
    if xml.is_ascii() {
        return std::borrow::Cow::Borrowed(xml);
    }
    let mut out = String::with_capacity(xml.len());
    for c in xml.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let _ = write!(out, "&#{};", c as u32);
        }
    }
    std::borrow::Cow::Owned(out)
}

pub const XML_HEADER: &str = "<?xml version=\"1.0\" encoding=\"us-ascii\"?>";
pub const STORM_HEADER: &str = "<!DOCTYPE storm SYSTEM \"storm.dtd\">";

/// Case-insensitive substring search without allocating lowercase copies
/// of both sides (the item filter runs this over every base-game row).
/// ASCII fast path; non-ASCII falls back to full Unicode lowercasing.
#[must_use]
pub fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        if n.len() > h.len() {
            return false;
        }
        // Candidate scan on the first byte (both cases) instead
        // of comparing every window: most windows die on byte
        // one, and the iterator version paid a slice compare
        // setup per position over ~1M index rows per keystroke.
        let (lo, hi) = (n[0].to_ascii_lowercase(), n[0].to_ascii_uppercase());
        let last = h.len() - n.len();
        let mut i = 0;
        while i <= last {
            match h[i..=last].iter().position(|&b| b == lo || b == hi) {
                Some(off) => {
                    i += off;
                    if h[i..i + n.len()].eq_ignore_ascii_case(n) {
                        return true;
                    }
                    i += 1;
                }
                None => return false,
            }
        }
        return false;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Case-insensitive equality without allocating lowercased
/// copies (Browser pending-jump scans ran `to_lowercase()`
/// per entry per frame while waiting for a load). ASCII fast
/// path; otherwise Unicode lowercase comparison, matching
/// `a.to_lowercase() == b.to_lowercase()`.
#[must_use]
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
    }
}

/// ASCII case-insensitive suffix check, for file extensions: game files
/// are not consistent about `.XML` vs `.xml`, and lowercasing the whole
/// path just to check the end allocates.
#[must_use]
pub fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    // Byte-wise: slicing &text[len-suffix..] panics when a
    // multi-byte char straddles that boundary (fuzz-found).
    text.len() >= suffix.len()
        && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// ASCII case-insensitive prefix check, the mirror of
/// [`ends_with_ignore_case`]: lowercasing a whole path just
/// to test `libs/` / `data/` allocates per entry.
#[must_use]
pub fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// [`ends_with_ignore_case`] for paths: `\` in `text` counts
/// as `/`, so a pak inner path matches a `/`-separated suffix
/// without allocating a separator-normalized copy per entry
/// (the Browser goto scan runs this over the whole index).
#[must_use]
pub fn ends_with_path_suffix_ignore_case(text: &str, suffix: &str) -> bool {
    if text.len() < suffix.len() {
        return false;
    }
    text.as_bytes()[text.len() - suffix.len()..]
        .iter()
        .zip(suffix.as_bytes())
        .all(|(&a, &b)| {
            let a = if a == b'\\' { b'/' } else { a };
            a.eq_ignore_ascii_case(&b)
        })
}

/// ASCII case-insensitive ordering without allocating lowercased
/// copies (the one home for the sort/binary-search comparators in
/// cfg, files and pak). Non-ASCII bytes compare as themselves,
/// matching `to_ascii_lowercase` on both sides.
#[must_use]
pub fn cmp_ignore_ascii_case(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// `source:inner`, or just `inner` when source is empty (loose
/// files): the one home for the collected kinds' `location()`
/// (adb/material/audio each hand-copied it).
#[must_use]
pub fn source_location(source: &str, inner: &str) -> String {
    if source.is_empty() {
        inner.to_owned()
    } else {
        format!("{source}:{inner}")
    }
}

/// Whether `location` equals [`source_location`] without
/// building it (per-frame playing/probe comparisons in Audio
/// allocated a fresh location string per check).
#[must_use]
pub fn source_location_eq(source: &str, inner: &str, location: &str) -> bool {
    if source.is_empty() {
        location == inner
    } else {
        location.len() == source.len() + 1 + inner.len()
            && location.starts_with(source)
            && location.as_bytes()[source.len()] == b':'
            && location[source.len() + 1..] == *inner
    }
}

/// Lowercased copy only when needed: borrowed when already
/// lowercase (no uppercase char), matching `to_lowercase`
/// otherwise. For lowercase-keyed map lookups on paths that
/// are usually already folded.
#[must_use]
pub fn lowercase_cow(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().any(char::is_uppercase) {
        std::borrow::Cow::Owned(s.to_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// ASCII-only [`lowercase_cow`]: cfg cvar names are ASCII
/// and compared with `eq_ignore_ascii_case`, so Unicode
/// folding would change which keys merge.
#[must_use]
pub fn ascii_lowercase_cow(s: &str) -> std::borrow::Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(s.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// `file_name()`/`file_stem()` as a lossy String, empty when absent.
#[must_use]
pub fn os_string(s: Option<&std::ffi::OsStr>) -> String {
    s.map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// A region whose bytes are content, not markup: blank
/// lines inside it are kept and `/>` inside it is text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verbatim {
    Cdata,
    Comment,
}

impl Verbatim {
    const fn open(self) -> &'static str {
        match self {
            Self::Cdata => "<![CDATA[",
            Self::Comment => "<!--",
        }
    }
    const fn close(self) -> &'static str {
        match self {
            Self::Cdata => "]]>",
            Self::Comment => "-->",
        }
    }
}

/// Verbatim state after scanning `text` from `state`: markers
/// take effect in order, and the other kind's markers inside
/// a region are content (`<!--` in CDATA opens nothing).
/// The old contains-checks ended a line that closed one
/// CDATA and opened another as "not in CDATA", so the next
/// blank line — content — was dropped.
fn verbatim_after(mut state: Option<Verbatim>, text: &str) -> Option<Verbatim> {
    let mut rest = text;
    loop {
        if let Some(kind) = state {
            let Some(i) = rest.find(kind.close()) else {
                return state;
            };
            rest = &rest[i + kind.close().len()..];
            state = None;
        } else {
            let (i, kind) = [Verbatim::Cdata, Verbatim::Comment]
                .into_iter()
                .filter_map(|kind| rest.find(kind.open()).map(|i| (i, kind)))
                .min_by_key(|(i, _)| *i)?;
            rest = &rest[i + kind.open().len()..];
            state = Some(kind);
        }
    }
}

#[must_use]
pub fn remove_blank_lines(inp: &str) -> String {
    let mut out = String::with_capacity(inp.len());
    let mut verbatim = None;
    for line in inp.lines().filter(|l| {
        // Blank lines inside CDATA/comments are content.
        let keep = verbatim.is_some() || !l.trim().is_empty();
        verbatim = verbatim_after(verbatim, l);
        keep
    }) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

#[must_use]
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape_xml_into(&mut out, s);
    out
}

/// Append `s` XML-escaped to `out`; no allocation when nothing
/// needs escaping (the common case in renderers, which call this
/// per attribute/text node).
pub fn escape_xml_into(out: &mut String, s: &str) {
    if !s.contains(['&', '<', '>', '"', '\'', '\n', '\r', '\t']) {
        out.push_str(s);
        return;
    }
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Literal whitespace in attribute values is normalized
            // to spaces by XML parsers; character references are not.
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(c),
        }
    }
}

/// Single-pass reverse of the entities [`escape_xml`] emits (plus `&nbsp;`).
/// One scan, one allocation: the chained-`replace` version made
/// nine passes and up to nine Strings per call, and decoded text
/// is never rescanned, so `&amp;lt;` stays the literal `&lt;`.
/// Unknown entities and bare `&` pass through verbatim.
#[must_use]
pub fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let (decoded, len) = if tail.starts_with("&#10;") {
            ("\n", 5)
        } else if tail.starts_with("&#13;") {
            ("\r", 5)
        } else if tail.starts_with("&#9;") {
            ("\t", 4)
        } else if tail.starts_with("&nbsp;") {
            (" ", 6)
        } else if tail.starts_with("&apos;") {
            ("'", 6)
        } else if tail.starts_with("&quot;") {
            ("\"", 6)
        } else if tail.starts_with("&gt;") {
            (">", 4)
        } else if tail.starts_with("&lt;") {
            ("<", 4)
        } else if tail.starts_with("&amp;") {
            ("&", 5)
        } else {
            ("&", 1)
        };
        out.push_str(decoded);
        rest = &tail[len..];
    }
    out.push_str(rest);
    out
}

/// Valid XML name (attribute/element): letter or `_` first,
/// then letters/digits/`-`/`_`/`.`/`:`.
#[must_use]
pub fn is_xml_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

/// Extension after the last dot in the file name (only `/`
/// directories), `None` when there is none; a leading dot is
/// not an extension. The one home for the extraction the
/// scan filter, audio list and `--scan-paks` each re-derived.
#[must_use]
pub fn extension_of(name: &str) -> Option<&str> {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.rfind('.').filter(|&i| i > 0).map(|i| &file[i + 1..])
}

/// Filename stem: strips directory (only `/`) and last extension
/// (a leading dot is not an extension).
#[must_use]
pub fn stem_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rfind('.')
        .filter(|&i| i > 0)
        .map_or(name, |i| &name[..i])
}

/// Which form a table file name takes (was a `base: bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmlFileNaming {
    /// `<stem>.xml` — the base-game form.
    Base,
    /// `<stem>__<mod_id>.xml` — a mod's override form.
    ModSuffixed,
}

/// `<stem>__<id>.xml`, or `<stem>.xml` for [`XmlFileNaming::Base`].
/// The extension match is case-insensitive (`item.XML` is the
/// same table file; the old exact `.xml` strip produced
/// `item.XML__<mod>.xml`), and only a `__` with a table and a
/// suffix around it is a patch suffix.
#[must_use]
pub fn mod_xml_file(file_name: &str, mod_id: &str, naming: XmlFileNaming) -> String {
    let stem = if ends_with_ignore_case(file_name, ".xml") {
        &file_name[..file_name.len() - 4]
    } else {
        file_name
    };
    let stem = stem
        .rsplit_once("__")
        .filter(|(table, suffix)| !table.is_empty() && !suffix.is_empty())
        .map_or(stem, |(table, _)| table);
    match naming {
        XmlFileNaming::Base => format!("{stem}.xml"),
        XmlFileNaming::ModSuffixed => format!("{stem}__{mod_id}.xml"),
    }
}

/// Write XML the way the game files look: us-ascii header, no blank lines,
/// ` />` before self-closing tags. Unlike the Java version the `"/>`
/// replacement is not applied inside attribute values, text,
/// CDATA or comments — the old scan treated CDATA/comment
/// bodies as tag content, so `<![CDATA[a/>b]]>` saved back
/// as `a />b`, changing the text.
#[must_use]
pub fn normalize_xml(inp: &str) -> String {
    let body = remove_blank_lines(inp);
    let mut out = String::with_capacity(body.len() + 64);
    if !body.trim_start().starts_with("<?xml") {
        out.push_str(XML_HEADER);
        out.push('\n');
    }
    let mut in_tag = false;
    let mut quote: Option<char> = None;
    let mut verbatim: Option<Verbatim> = None;
    let mut rest = body.as_str();
    while !rest.is_empty() {
        if let Some(kind) = verbatim {
            // Copy through the close marker untouched.
            let found = rest.find(kind.close());
            let end = found.map_or(rest.len(), |i| i + kind.close().len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            if found.is_some() {
                verbatim = None;
                in_tag = false;
            }
            continue;
        }
        if quote.is_none()
            && rest.starts_with('<')
            && let Some(kind) = [Verbatim::Cdata, Verbatim::Comment]
                .into_iter()
                .find(|kind| rest.starts_with(kind.open()))
        {
            out.push_str(kind.open());
            rest = &rest[kind.open().len()..];
            verbatim = Some(kind);
            continue;
        }
        let c = rest.chars().next().expect("rest non-empty");
        let next = rest[c.len_utf8()..].chars().next();
        rest = &rest[c.len_utf8()..];
        match quote {
            Some(q) => {
                out.push(c);
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '<' => {
                    in_tag = true;
                    out.push(c);
                }
                '>' => {
                    in_tag = false;
                    out.push(c);
                }
                '"' | '\'' if in_tag => {
                    quote = Some(c);
                    out.push(c);
                }
                '/' if in_tag && next == Some('>') => {
                    if !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push('/');
                }
                _ => out.push(c),
            },
        }
    }
    out
}

/// Sort + dedup in place, returning the vec for chaining.
#[must_use]
pub fn sorted_unique<T: Ord>(mut values: Vec<T>) -> Vec<T> {
    values.sort();
    values.dedup();
    values
}

pub fn write_xml(inp: &str, out_file: &Path) -> Result<()> {
    write_atomic(out_file, normalize_xml(inp).as_bytes())
}

/// Write via a temp file in the same directory + rename, so a crash or
/// disk-full never leaves a truncated target. The temp name is
/// random and opened `create_new`: the old predictable
/// `tmp-<pid>-<counter>` name could be pre-planted as a symlink
/// and `File::create` would have followed it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut attempt = 0;
    let (tmp, mut file) = loop {
        let tmp = path.with_extension(format!("tmp-{}", random_string(12)));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                attempt += 1;
            }
            Err(e) => return Err(e.into()),
        }
    };
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        crate::props::replace_file(&tmp, path)
    })();
    if result.is_err() {
        // Cleanup only; the write error is already propagating.
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Java `Double.toString`-ish formatting used for attribute values:
/// NaN/infinity become `1` (Java version), integral values lose the `.0`.
#[must_use]
pub fn format_double(d: f64) -> String {
    if !d.is_finite() {
        return "1".to_owned();
    }
    if d == d.round() && d.abs() < 9.007_199_254_740_992e15 {
        return format!("{}", d.round() as i64);
    }
    format!("{d}")
}

/// Buff-param values keep Java's `25.0` style.
#[must_use]
pub fn format_double_java(d: f64) -> String {
    if !d.is_finite() {
        return "1.0".to_owned();
    }
    if d == d.trunc() && d.abs() < 1e15 {
        return format!("{d:.1}");
    }
    format!("{d}")
}

/// Parse like Java `Double.parseDouble` where it matters: accepts
/// `NaN`, `Infinity`, trailing `d`/`f`, hex floats are rejected here.
#[must_use]
pub fn parse_double(s: &str) -> Option<f64> {
    let t = s.trim();
    match t {
        "NaN" | "+NaN" | "-NaN" => return Some(f64::NAN),
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let t = t.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(t);
    if t.is_empty() || t.contains('_') {
        return None;
    }
    t.parse::<f64>().ok()
}

/// Canonical 36-char hyphenated UUID. Java `UUID.fromString`
/// also accepts shortened forms; only the canonical shape
/// counts, so ids stay verbatim. Shape check first:
/// `parse_str` on every string attribute is wasted work.
#[must_use]
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.as_bytes().get(8) == Some(&b'-') && uuid::Uuid::parse_str(s).is_ok()
}

/// Fresh random (v4) UUID, canonical hyphenated form.
#[must_use]
pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        out.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    out.truncate(n);
    out
}

/// Lowercase hex string of `n` characters (Java: `1..=999_999`).
#[must_use]
pub fn random_string(n: usize) -> String {
    assert!(
        (1..=999_999).contains(&n),
        "chars must be between 1 and 999_999"
    );
    let bytes = random_bytes(n.div_ceil(2));
    let mut s = String::with_capacity(n);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s.truncate(n);
    s
}

#[must_use]
pub fn random_letters(n: usize) -> String {
    random_bytes(n)
        .iter()
        .map(|b| (b'a' + (b % 26)) as char)
        .collect()
}

/// `yyyy-MM-dd` for today (UTC; only used as a mod's created-on default).
fn now_civil() -> ((i64, u32, u32), i64, std::time::Duration) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    (
        civil_from_days(secs.div_euclid(86_400)),
        secs.rem_euclid(86_400),
        now,
    )
}

#[must_use]
pub fn today() -> String {
    let ((y, m, d), _, _) = now_civil();
    format!("{y:04}-{m:02}-{d:02}")
}

/// Timestamp precision (was a `millis: bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampPrecision {
    Seconds,
    Millis,
}

/// `yyyyMMdd-HHmmss` / with millis, UTC, for backup/trash folder names.
/// Java used local time; the names only need to sort and be unique.
#[must_use]
pub fn timestamp(precision: TimestampPrecision) -> String {
    let ((y, mo, d), tod, now) = now_civil();
    let base = format!(
        "{y:04}{mo:02}{d:02}-{:02}{:02}{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    );
    match precision {
        TimestampPrecision::Millis => format!("{base}-{:03}", now.subsec_millis()),
        TimestampPrecision::Seconds => base,
    }
}

#[must_use]
pub const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Human timestamp for reports: `yyyy-MM-dd HH:mm:ss` UTC.
#[must_use]
pub fn datetime_string() -> String {
    let ((y, mo, d), tod, _) = now_civil();
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Total size + file count under `root`, recursively. Symlinks are
/// counted as files and never followed (a planted link must not make
/// the walk escape, or loop). Missing/unreadable entries count as 0,
/// so a not-yet-created Trash/Backups dir reports `(0, 0)`.
#[must_use]
pub fn dir_usage(root: &Path) -> (u64, usize) {
    fn walk(dir: &Path, bytes: &mut u64, files: &mut usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            // DirEntry::metadata does not follow symlinks.
            if meta.is_dir() {
                walk(&entry.path(), bytes, files);
            } else {
                *bytes = bytes.saturating_add(meta.len());
                *files += 1;
            }
        }
    }
    let mut usage = (0u64, 0usize);
    walk(root, &mut usage.0, &mut usage.1);
    usage
}

/// Human-readable byte size for Settings (`512 B`, `1.5 KiB`,
/// `23.4 MiB`, `1.2 GiB`).
#[must_use]
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Free bytes on the filesystem holding `path` (nearest existing
/// ancestor), or `None` when the query fails — callers treat
/// unknown as "proceed", never as "full".
#[must_use]
pub fn available_space(path: &Path) -> Option<u64> {
    let mut dir = path;
    loop {
        if let Ok(free) = fs4::available_space(dir) {
            return Some(free);
        }
        dir = dir.parent()?;
    }
}

/// Fail before writing when `needed` bytes plainly do not fit on
/// the filesystem holding `path`, instead of dying mid-extraction
/// / mid-export with a half-written tree. A failed free-space
/// query does not block the operation.
pub fn ensure_disk_space(path: &Path, needed: u64, what: &str) -> Result<()> {
    if let Some(free) = available_space(path)
        && free < needed
    {
        return Err(crate::error::Error::DiskSpace {
            what: what.to_owned(),
            needed,
            free,
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// Unique temp dir for one test (pid + counter, so parallel tests
/// and repeated calls never collide), created empty.
#[cfg(any(test, feature = "test-util"))]
pub fn temp_dir(name: &str) -> std::path::PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("modforge-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir for tests is creatable");
    dir
}

#[cfg(test)]
mod tests;
