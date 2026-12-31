//! Lua script support: entry point `Scripts/Mods/<modid>.lua` runs at
//! startup; sibling `<modid>_*.lua` modules load via `Script.LoadScript`.

use std::path::{Path, PathBuf};

/// A `.lua` file belonging to a mod, loose or inside a pak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaScript {
    /// Path inside the mod's Data mirror, e.g. `Scripts/Mods/my_mod.lua`.
    pub inner: String,
    /// Loose file on disk when present (editable in place).
    pub loose: Option<PathBuf>,
    /// Pak it was found in, when not loose.
    pub pak: Option<PathBuf>,
    /// Held bytes when the mod folder is gone after a
    /// full load: read fallback, disk wins.
    pub held: Option<std::sync::Arc<[u8]>>,
}

impl LuaScript {
    #[must_use]
    pub fn is_entry_point(&self, mod_id: &str) -> bool {
        // Alloc-free prefix/suffix/middle compare (was a
        // format! per script per call).
        let inner = self.inner.as_bytes();
        let (prefix, suffix) = (b"Scripts/Mods/", b".lua");
        inner.len() == prefix.len() + mod_id.len() + suffix.len()
            && inner[..prefix.len()].eq_ignore_ascii_case(prefix)
            && inner[prefix.len() + mod_id.len()..].eq_ignore_ascii_case(suffix)
            && inner[prefix.len()..prefix.len() + mod_id.len()]
                .eq_ignore_ascii_case(mod_id.as_bytes())
    }
    pub fn read(&self) -> std::io::Result<String> {
        if let Some(path) = &self.loose
            && path.is_file()
        {
            return std::fs::read_to_string(path);
        }
        if let Some(held) = &self.held {
            return String::from_utf8(held.to_vec()).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("script {} is not valid UTF-8: {e}", self.inner),
                )
            });
        }
        if let Some(path) = &self.loose {
            return std::fs::read_to_string(path);
        }
        if let Some(pak) = &self.pak
            && let Some(data) =
                crate::pak::read_entry(pak, &self.inner).map_err(std::io::Error::other)?
        {
            // Strict, like the loose read: lossy conversion
            // would silently mangle the script on save.
            return String::from_utf8(data).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("script {} is not valid UTF-8: {e}", self.inner),
                )
            });
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "script not found",
        ))
    }
}

/// All `.lua` scripts of a mod folder: loose under `Data/` plus entries
/// inside `Data/*.pak` (loose wins on duplicate inner paths).
#[must_use]
pub fn collect_scripts(mod_folder: &Path) -> Vec<LuaScript> {
    let mut scripts = crate::pak::collect_mod_files(
        mod_folder,
        "lua",
        |inner, file| {
            Some(LuaScript {
                inner,
                loose: Some(file.to_path_buf()),
                pak: None,
                held: None,
            })
        },
        |pak, names| {
            names
                .into_iter()
                .map(|inner| LuaScript {
                    inner,
                    loose: None,
                    pak: Some(pak.to_path_buf()),
                    held: None,
                })
                .collect()
        },
    );
    // ASCII-insensitive order without a lowercase key per
    // script. Caveat: non-ASCII inners now order by raw
    // bytes where Unicode lowercase folding tied/differed
    // (e.g. Ä vs ä) — script paths are ASCII in practice,
    // and the sort stays stable for ASCII-case ties.
    scripts.sort_by(|a, b| crate::util::cmp_ignore_ascii_case(&a.inner, &b.inner));
    scripts
}

/// `Script.LoadScript("...")` targets referenced by a script.
/// Lexer pass: refs inside comments, strings and long strings
/// are not refs, and the identifier must be whole
/// (`xLoadScript` does not count).
#[must_use]
pub fn load_script_refs(source: &str) -> Vec<String> {
    // Memchr-backed precheck: most scripts never call it.
    if !source.contains("LoadScript") {
        return Vec::new();
    }
    let bytes = source.as_bytes();
    let mut refs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if let Some((level, open_end)) = long_bracket_open(bytes, i + 2) {
                    i = long_bracket_close(source, open_end, level)
                        .map_or(bytes.len(), |(_, end)| end);
                } else {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'[' => {
                i = match long_bracket_open(bytes, i) {
                    Some((level, open_end)) => long_bracket_close(source, open_end, level)
                        .map_or(bytes.len(), |(_, end)| end),
                    None => i + 1,
                };
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if &source[start..i] != "LoadScript" {
                    continue;
                }
                let rest = source[i..].trim_start();
                let Some(rest) = rest.strip_prefix('(') else {
                    continue;
                };
                let rest = rest.trim_start();
                let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                    continue;
                };
                if let Some(end) = rest[1..].find(quote) {
                    refs.push(rest[1..=end].replace('\\', "/"));
                }
            }
            _ => i += 1,
        }
    }
    refs
}

/// `LoadScript` targets referenced by `scripts` but absent from
/// `known` (lowercased inner paths), in script order, deduplicated.
///
/// Pak scripts are bulk-read: grouped by pak and decompressed in
/// parallel with one central-directory scan per pak. Reading each
/// script through [`LuaScript::read`] instead reopened the pak and
/// rescanned its directory per script — 26k pak opens for the base
/// game's Scripts.pak, which made opening the Lua tab crawl.
#[must_use]
pub fn missing_load_script_refs<S: std::hash::BuildHasher>(
    scripts: &[LuaScript],
    known: &std::collections::HashSet<String, S>,
) -> Vec<String> {
    // Refs stored index-keyed by script slot, only when
    // non-empty. Duplicate inner paths (case-insensitive)
    // share the first index's slot and the last read wins
    // — including an empty read clearing earlier refs, as
    // the old inner-keyed map did. Loose reads happen
    // first, pak reads overwrite them, pak entry order
    // decides within a pak: the historical precedence.
    let mut slot_of: crate::util::FastMap<String, usize> = crate::util::FastMap::default();
    slot_of.reserve(scripts.len());
    for (i, script) in scripts.iter().enumerate() {
        slot_of
            .entry(crate::util::lowercase_cow(&script.inner).into_owned())
            .or_insert(i);
    }
    let mut refs_by_slot: Vec<Option<Vec<String>>> = vec![None; scripts.len()];
    let mut store = |slot: usize, refs: Vec<String>| {
        refs_by_slot[slot] = (!refs.is_empty()).then_some(refs);
    };
    let mut pak_wanted: Vec<(PathBuf, crate::util::FastMap<String, usize>)> = Vec::new();
    for script in scripts {
        let slot = slot_of[crate::util::lowercase_cow(&script.inner).as_ref()];
        if let Some(path) = &script.loose
            && path.is_file()
        {
            if let Ok(text) = std::fs::read_to_string(path) {
                store(slot, load_script_refs(&text));
            }
        } else if let Some(held) = &script.held {
            store(slot, load_script_refs(&String::from_utf8_lossy(held)));
        } else if let Some(pak) = &script.pak {
            let key = crate::util::lowercase_cow(&script.inner).into_owned();
            match pak_wanted.iter_mut().find(|(p, _)| p == pak) {
                Some((_, wanted)) => {
                    wanted.insert(key, slot);
                }
                None => {
                    pak_wanted.push((pak.clone(), [(key, slot)].into_iter().collect()));
                }
            }
        }
    }
    for (pak, wanted) in &pak_wanted {
        // A skipped script only weakens the missing-refs
        // list; it cannot corrupt anything.
        let (found, _skipped) = crate::pak::map_entries_parallel(
            pak,
            // Cow: already-lowercase entry names (the bulk of a
            // Scripts.pak) look up without allocating.
            |name| wanted.contains_key(crate::util::lowercase_cow(name).as_ref()),
            |name, data| {
                // Most scripts never call LoadScript: skip the
                // lossy UTF-8 conversion for those entirely.
                // Candidate scan on `L` (memchr-ish) instead
                // of a windows() compare at every byte.
                let refs = if contains_load_script(data) {
                    load_script_refs(&String::from_utf8_lossy(data))
                } else {
                    Vec::new()
                };
                (crate::util::lowercase_cow(name).into_owned(), refs)
            },
        );
        for (name, refs) in found {
            if let Some(&slot) = wanted.get(&name) {
                store(slot, refs);
            }
        }
    }
    let mut missing: Vec<String> = Vec::new();
    let mut seen_missing: crate::util::FastSet<&str> = crate::util::FastSet::default();
    for script in scripts {
        let slot = slot_of[crate::util::lowercase_cow(&script.inner).as_ref()];
        let Some(refs) = &refs_by_slot[slot] else {
            continue;
        };
        for r in refs {
            if !known.contains(crate::util::lowercase_cow(r).as_ref())
                && seen_missing.insert(r.as_str())
            {
                missing.push(r.clone());
            }
        }
    }
    missing
}

/// `LoadScript` substring search scanning for candidate
/// `L` bytes first (the byte-slice `position` search is
/// memchr-backed in practice).
fn contains_load_script(data: &[u8]) -> bool {
    let needle = b"LoadScript";
    let mut i = 0;
    while let Some(off) = data[i..].iter().position(|&b| b == b'L') {
        i += off;
        if data[i..].starts_with(needle) {
            return true;
        }
        i += 1;
    }
    false
}

/// One syntax problem with its position, so the editor can
/// jump to (and select) the offending span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxProblem {
    pub message: String,
    /// Byte offset of the span start.
    pub byte: usize,
    /// Byte offset just past the span.
    pub end: usize,
    /// 1-based line of `byte`.
    pub line: usize,
    /// 1-based column (in chars) of `byte`.
    pub column: usize,
}

fn problem(source: &str, message: &str, byte: usize, end: usize) -> SyntaxProblem {
    let before = &source[..byte.min(source.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(1, |l| l.chars().count() + 1);
    SyntaxProblem {
        message: message.to_owned(),
        byte,
        end: end.max(byte).min(source.len()),
        line,
        column,
    }
}

/// Normalize CRLF/CR line endings to LF (and drop a leading
/// BOM): the editor buffer form. Unedited files keep their
/// original bytes; once edited, the buffer is normalized so
/// cursor math, syntax positions and saves are consistent.
#[must_use]
pub fn normalize_line_endings(text: &str) -> std::borrow::Cow<'_, str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !text.contains('\r') {
        return std::borrow::Cow::Borrowed(text);
    }
    std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Cheap syntax sanity: unterminated strings/comments and unbalanced
/// block keywords, with positions. Not a full parser — catches the
/// common breakage. The lexer follows real Lua here: long brackets
/// with levels (`[==[ ]==]`, also in comments), backslash-newline
/// (LF, CR or CRLF) inside a short string, a leading BOM and a
/// `#!` first line are all valid — vanilla scripts use the
/// backslash-CRLF form, which used to false-positive as an
/// unterminated string.
#[must_use]
pub fn syntax_problem_details(source: &str) -> Vec<SyntaxProblem> {
    let bytes = source.as_bytes();
    // BOM and shebang line are not Lua tokens.
    let mut i = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    if bytes.get(i) == Some(&b'#') {
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
    }
    // Stack of (keyword, byte) for block openers, so an
    // unbalanced report points at the unclosed opener.
    let mut stack: Vec<(&str, usize)> = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if let Some((level, open_end)) = long_bracket_open(bytes, i + 2) {
                    match long_bracket_close(source, open_end, level) {
                        Some((_, end)) => i = end,
                        None => {
                            return vec![problem(
                                source,
                                "unterminated block comment",
                                i,
                                bytes.len(),
                            )];
                        }
                    }
                } else {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            quote @ (b'"' | b'\'') => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        // Escape: skip the next char; a newline
                        // (LF/CR/CRLF) after the backslash is a
                        // line continuation, not the end.
                        b'\\' => {
                            i += 1;
                            match bytes.get(i) {
                                Some(b'\r') => {
                                    i += 1;
                                    if bytes.get(i) == Some(&b'\n') {
                                        i += 1;
                                    }
                                }
                                Some(_) => i += 1,
                                None => {}
                            }
                        }
                        b'\n' | b'\r' => break,
                        c if c == quote => {
                            closed = true;
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                if !closed {
                    return vec![problem(source, "unterminated string", start, i)];
                }
            }
            b'[' => match long_bracket_open(bytes, i) {
                Some((level, open_end)) => match long_bracket_close(source, open_end, level) {
                    Some((_, end)) => i = end,
                    None => {
                        return vec![problem(source, "unterminated long string", i, bytes.len())];
                    }
                },
                None => i += 1,
            },
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                match &source[start..i] {
                    kw @ ("function" | "if" | "do" | "repeat") => stack.push((kw, start)),
                    kw @ ("end" | "until") if stack.pop().is_none() => {
                        return vec![problem(source, &format!("unexpected '{kw}'"), start, i)];
                    }
                    _ => {}
                }
            }
            _ => i += 1,
        }
    }
    if let Some((kw, at)) = stack.first() {
        return vec![problem(
            source,
            &format!(
                "unbalanced blocks: {} unclosed (first: '{kw}')",
                stack.len()
            ),
            *at,
            at + kw.len(),
        )];
    }
    Vec::new()
}

/// [`syntax_problem_details`] as plain messages with positions,
/// for scan/report output.
#[must_use]
pub fn syntax_problems(source: &str) -> Vec<String> {
    syntax_problem_details(source)
        .into_iter()
        .map(|p| format!("{} at line {}, column {}", p.message, p.line, p.column))
        .collect()
}

/// What a completion inserts, for icon/colour and cursor placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// An API or standard-library table (`System`, `string`, ...).
    Table,
    /// A callable: API function, method, or standard-library global.
    Function,
    Keyword,
    /// An identifier defined in the current file.
    Identifier,
}

/// One autocomplete candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// Text replacing the typed prefix.
    pub insert: String,
    /// Signature or origin shown next to the candidate.
    pub detail: String,
    /// One-line description, possibly empty.
    pub summary: String,
    pub kind: CompletionKind,
    /// Insert `()` after the name and put the cursor inside when true,
    /// after the closing paren when false (no-arg functions).
    pub takes_args: bool,
}

/// Candidates for the word ending at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completions {
    /// Byte offset where the typed prefix starts; accepting a candidate
    /// replaces `replace_start..cursor` with its `insert` text.
    pub replace_start: usize,
    pub prefix: String,
    pub items: Vec<Completion>,
}

const LUA_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

const LUA_GLOBALS: &[&str] = &[
    "assert",
    "error",
    "getmetatable",
    "ipairs",
    "next",
    "pairs",
    "pcall",
    "print",
    "rawequal",
    "rawget",
    "rawset",
    "select",
    "setmetatable",
    "tonumber",
    "tostring",
    "type",
    "unpack",
    "xpcall",
];

const MAX_COMPLETIONS: usize = 50;

const fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// If a long bracket (`[[`, `[==[`, ...) opens at `i`, returns its level
/// and the offset just past the opening bracket. The one home for
/// the Lua lexers here and in core's merge path scanner.
#[must_use]
pub fn long_bracket_open(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while bytes.get(j) == Some(&b'=') {
        j += 1;
    }
    (bytes.get(j) == Some(&b'[')).then(|| (j - i - 1, j + 1))
}

/// The matching long-bracket close at or after `from`:
/// `(content_end, offset just past the close)`.
#[must_use]
pub fn long_bracket_close(source: &str, from: usize, level: usize) -> Option<(usize, usize)> {
    // Static spellings for the levels real scripts use: the
    // substring search keeps its memchr fast path without a
    // format! allocation per long string/comment.
    let close: std::borrow::Cow<'_, str> = match level {
        0 => std::borrow::Cow::Borrowed("]]"),
        1 => std::borrow::Cow::Borrowed("]=]"),
        2 => std::borrow::Cow::Borrowed("]==]"),
        _ => std::borrow::Cow::Owned(format!("]{}]", "=".repeat(level))),
    };
    source[from..]
        .find(close.as_ref())
        .map(|end| (from + end, from + end + close.len()))
}

/// If a string/comment/long-bracket starts at `i`, skip it within
/// `limit`: `Ok(next)` = closed, resume at `next`; `Err(resume)` =
/// unterminated within the limit (resume is where a full-file scan
/// picks up again: after the newline that ended a string, else the
/// limit). `None` = no such construct at `i`.
fn skip_string_or_comment(source: &str, i: usize, limit: usize) -> Option<Result<usize, usize>> {
    let bytes = source.as_bytes();
    match bytes[i] {
        b'-' if bytes.get(i + 1) == Some(&b'-') => {
            if let Some((level, open_end)) = long_bracket_open(bytes, i + 2) {
                Some(match long_bracket_close(source, open_end, level) {
                    Some((_, end)) if end <= limit => Ok(end),
                    _ => Err(limit),
                })
            } else {
                Some(match source[i..limit].find('\n') {
                    Some(nl) => Ok(i + nl + 1),
                    None => Err(limit),
                })
            }
        }
        quote @ (b'"' | b'\'') => {
            let mut j = i + 1;
            while j < limit {
                match bytes[j] {
                    b'\\' => j += 1,
                    b'\n' => return Some(Err(j + 1)),
                    c if c == quote => return Some(Ok(j + 1)),
                    _ => {}
                }
                j += 1;
            }
            Some(Err(limit))
        }
        b'[' => long_bracket_open(bytes, i).map(|(level, open_end)| {
            match long_bracket_close(source, open_end, level) {
                Some((_, end)) if end <= limit => Ok(end),
                _ => Err(limit),
            }
        }),
        _ => None,
    }
}

/// True when `source[..cursor]` ends inside a string or comment, where
/// completing identifiers makes no sense.
fn in_string_or_comment(source: &str, cursor: usize) -> bool {
    let mut i = 0;
    while i < cursor {
        match skip_string_or_comment(source, i, cursor) {
            Some(Ok(next)) => i = next,
            Some(Err(_)) => return true,
            None => i += 1,
        }
    }
    false
}

/// Identifier tokens outside strings/comments: (start, end, text).
fn ident_tokens(source: &str) -> Vec<(usize, usize, &str)> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(skipped) = skip_string_or_comment(source, i, bytes.len()) {
            i = skipped.unwrap_or_else(|resume| resume);
        } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            tokens.push((start, i, &source[start..i]));
        } else {
            i += 1;
        }
    }
    tokens
}

/// Identifiers a file defines: bare names (`local x`, `function f`,
/// top-level `x =`) and members (`function t.f`, `t.f =`).
/// Borrowed from the source: completions run per keystroke
/// and only read the names, so owning a copy of every
/// defined identifier was pure allocation.
/// Which defined names a completion query can use:
/// filtering during collection keeps non-matching names
/// out of the dedup sets and output Vecs entirely (the
/// token scan itself is the floor).
#[derive(Clone, Copy)]
enum DefinedQuery<'a> {
    Bare(&'a str),
    Members { receiver: &'a str, prefix: &'a str },
}

fn defined_identifiers<'a>(
    source: &'a str,
    query: DefinedQuery,
) -> (Vec<&'a str>, Vec<(&'a str, &'a str)>) {
    let tokens = ident_tokens(source);
    let bytes = source.as_bytes();
    let mut bare: Vec<&'a str> = Vec::new();
    let mut members: Vec<(&'a str, &'a str)> = Vec::new();
    // Dedup sets borrowing the source: linear `contains` over
    // the output Vecs made this O(n^2) on files defining
    // thousands of identifiers (completions run per keystroke).
    let mut bare_seen: crate::util::FastSet<&str> = crate::util::FastSet::default();
    let mut member_seen: crate::util::FastSet<(&str, &str)> = crate::util::FastSet::default();
    let mut push_bare = |name: &'a str, bare: &mut Vec<&'a str>| {
        let wanted =
            matches!(&query, DefinedQuery::Bare(prefix) if match_score(name, prefix).is_some());
        if wanted && !LUA_KEYWORDS.contains(&name) && bare_seen.insert(name) {
            bare.push(name);
        }
    };
    let member_wanted = |receiver: &str, member: &str| matches!(&query, DefinedQuery::Members { receiver: r, prefix } if *r == receiver && match_score(member, prefix).is_some());
    // Significant byte before/after a token (skipping spaces and tabs).
    let prev_byte = |start: usize| {
        bytes[..start]
            .iter()
            .rev()
            .find(|c| **c != b' ' && **c != b'\t')
            .copied()
    };
    let next_byte = |end: usize| {
        bytes[end..]
            .iter()
            .find(|c| **c != b' ' && **c != b'\t')
            .copied()
    };
    for (idx, &(start, end, name)) in tokens.iter().enumerate() {
        match name {
            "local" => {
                // local [function] a [, b ...]
                let mut j = idx + 1;
                if tokens.get(j).is_some_and(|t| t.2 == "function") {
                    j += 1;
                }
                while let Some(&(_, tok_end, tok)) = tokens.get(j) {
                    if LUA_KEYWORDS.contains(&tok) {
                        break;
                    }
                    push_bare(tok, &mut bare);
                    if next_byte(tok_end) == Some(b',') {
                        j += 1;
                    } else {
                        break;
                    }
                }
            }
            "function" => {
                // function a [.b|:b ...] ( — last segment is the member
                if let Some(&(_, _, first)) = tokens.get(idx + 1) {
                    let mut receiver = first;
                    let mut member = None;
                    let mut j = idx + 1;
                    while let Some(&(_, _, seg)) = tokens.get(j + 1) {
                        let sep = prev_byte(tokens[j + 1].0);
                        if sep != Some(b'.') && sep != Some(b':') {
                            break;
                        }
                        receiver = if member.is_none() { first } else { receiver };
                        member = Some(seg);
                        j += 1;
                    }
                    match member {
                        Some(m) => {
                            push_bare(first, &mut bare);
                            if member_wanted(receiver, m) && member_seen.insert((receiver, m)) {
                                members.push((receiver, m));
                            }
                        }
                        None => push_bare(first, &mut bare),
                    }
                }
            }
            _ => {
                // t.f = ... / top-level x = ...
                if next_byte(end) == Some(b'=')
                    && bytes.get(end + 1) != Some(&b'=')
                    && matches!(prev_byte(start), None | Some(b'\n'))
                {
                    push_bare(name, &mut bare);
                }
                if prev_byte(start) == Some(b'.')
                    && let Some(&(_, _, receiver)) = idx.checked_sub(1).and_then(|p| tokens.get(p))
                    && next_byte(end) == Some(b'=')
                    && member_wanted(receiver, name)
                    && member_seen.insert((receiver, name))
                {
                    members.push((receiver, name));
                }
            }
        }
    }
    (bare, members)
}

/// Prefix match quality: 0 = exact-case prefix, 1 = case-insensitive
/// prefix, `None` = no match. The already-typed word itself never
/// completes to itself.
fn match_score(name: &str, prefix: &str) -> Option<u8> {
    if name == prefix {
        None
    } else if name.starts_with(prefix) {
        Some(0)
    } else if name.len() >= prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(1)
    } else {
        None
    }
}

fn api_completion(f: &crate::lua_api::ApiFunction, detail: String) -> Completion {
    Completion {
        insert: f.name.to_owned(),
        detail,
        summary: f.summary.to_owned(),
        kind: CompletionKind::Function,
        takes_args: f.takes_args(),
    }
}

/// Rank API functions: exact-case prefix first, confirmed before
/// unconfirmed, then by usage, then alphabetically.
fn rank_api<'a>(
    funcs: impl Iterator<Item = &'a crate::lua_api::ApiFunction>,
    prefix: &str,
) -> Vec<&'a crate::lua_api::ApiFunction> {
    let mut scored: Vec<(u8, &crate::lua_api::ApiFunction)> = funcs
        .filter_map(|f| match_score(f.name, prefix).map(|s| (s, f)))
        .collect();
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(b.1.confirmed.cmp(&a.1.confirmed))
            .then(b.1.uses.cmp(&a.1.uses))
            .then(a.1.name.cmp(b.1.name))
    });
    scored.into_iter().map(|(_, f)| f).collect()
}

/// Completions for a receiver that is not a known API table: members
/// defined in this file first, then method names from every API table,
/// deduplicated by name keeping the best-ranked table's signature.
fn unknown_receiver_completions(source: &str, receiver: &str, prefix: &str) -> Vec<Completion> {
    let mut items: Vec<Completion> = Vec::new();
    let (_, members) = defined_identifiers(source, DefinedQuery::Members { receiver, prefix });
    let mut member_names: Vec<&str> = members
        .iter()
        .filter(|(r, _)| *r == receiver)
        .map(|(_, m)| *m)
        .filter(|m| match_score(m, prefix).is_some())
        .collect();
    member_names.sort_unstable();
    // The caller truncates to MAX_COMPLETIONS; building
    // past it (a one-letter prefix ranks most of the API)
    // formatted details nobody sees.
    member_names.truncate(MAX_COMPLETIONS);
    let member_names_set: crate::util::FastSet<&str> = member_names.iter().copied().collect();
    items.extend(member_names.into_iter().map(|m| Completion {
        insert: m.to_owned(),
        detail: format!("{receiver}.{m} (defined in this file)"),
        summary: String::new(),
        kind: CompletionKind::Function,
        takes_args: true,
    }));
    let ranked = rank_api(crate::lua_api::API_FUNCTIONS.iter(), prefix);
    let mut seen: crate::util::FastSet<&str> = member_names_set;
    for f in ranked {
        if items.len() >= MAX_COMPLETIONS {
            break;
        }
        if !seen.insert(f.name) {
            continue;
        }
        let tables = crate::lua_api::function_name_count(f.name);
        let detail = if tables > 1 {
            format!("{}  (+{} more tables)", f.signature, tables - 1)
        } else {
            f.signature.to_owned()
        };
        items.push(api_completion(f, detail));
    }
    items
}

/// Completions for a bare prefix (no receiver): API and standard-library
/// tables, identifiers defined in this file, standard-library globals,
/// then keywords.
fn bare_completions(source: &str, prefix: &str) -> Vec<Completion> {
    fn group<'a>(
        names: impl Iterator<Item = &'a str>,
        detail: impl Fn(&str) -> String,
        prefix: &str,
        kind: CompletionKind,
        takes_args: bool,
        dedup: bool,
    ) -> Vec<Completion> {
        // Detail built only for matches: formatting one per
        // candidate name (thousands of defined identifiers)
        // before filtering was most of the allocs here.
        let mut items: Vec<Completion> = names
            .filter(|n| match_score(n, prefix).is_some())
            .map(|n| Completion {
                insert: n.to_owned(),
                detail: detail(n),
                summary: String::new(),
                kind,
                takes_args,
            })
            .collect();
        items.sort_by(|a, b| a.insert.cmp(&b.insert));
        if dedup {
            items.dedup_by(|a, b| a.insert == b.insert);
        }
        items
    }
    let mut items = group(
        crate::lua_api::api_tables()
            .iter()
            .copied()
            .chain(crate::lua_api::STDLIB_TABLES.iter().copied()),
        |t| {
            if crate::lua_api::STDLIB_TABLES.contains(&t) {
                "Lua standard library".to_owned()
            } else {
                format!("{t}.* — KCD2 Lua API table")
            }
        },
        prefix,
        CompletionKind::Table,
        false,
        true,
    );
    let (bare, _) = defined_identifiers(source, DefinedQuery::Bare(prefix));
    items.extend(group(
        bare.iter().copied(),
        |_| "defined in this file".to_owned(),
        prefix,
        CompletionKind::Identifier,
        false,
        false,
    ));
    items.extend(group(
        LUA_GLOBALS.iter().copied(),
        |g| format!("{g}(...) — Lua standard library"),
        prefix,
        CompletionKind::Function,
        true,
        false,
    ));
    items.extend(group(
        LUA_KEYWORDS.iter().copied(),
        |_| "Lua keyword".to_owned(),
        prefix,
        CompletionKind::Keyword,
        false,
        false,
    ));
    items
}

/// Autocomplete candidates at byte offset `cursor` in Lua `source`.
///
/// Contexts: `Sys|` completes table names, keywords, standard-library
/// globals and identifiers defined in the file; `System.Log|` completes
/// that table's functions; `entity:Get|` (or any unknown receiver)
/// completes method names across all API tables plus members the file
/// defines on that receiver. Inside strings and comments, and for a
/// bare prefix shorter than two characters, returns `None`.
#[must_use]
pub fn completions(source: &str, cursor: usize) -> Option<Completions> {
    let cursor = cursor.min(source.len());
    let cursor = (0..=cursor)
        .rev()
        .find(|&i| source.is_char_boundary(i))
        .unwrap_or(0);
    if in_string_or_comment(source, cursor) {
        return None;
    }
    let bytes = source.as_bytes();
    let mut start = cursor;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    // A prefix starting with a digit is a number literal, not a name.
    if start < cursor && bytes[start].is_ascii_digit() {
        return None;
    }
    let prefix = &source[start..cursor];
    // Receiver: `recv.` / `recv:` immediately before the prefix.
    let receiver = if start >= 2 && (bytes[start - 1] == b'.' || bytes[start - 1] == b':') {
        let mut recv_start = start - 1;
        while recv_start > 0 && is_ident_byte(bytes[recv_start - 1]) {
            recv_start -= 1;
        }
        (recv_start < start - 1).then(|| &source[recv_start..start - 1])
    } else {
        None
    };

    if receiver.is_none() && prefix.len() < 2 {
        return None;
    }
    let mut items = match receiver {
        Some(receiver) => {
            let table_funcs = crate::lua_api::table_functions(receiver);
            if table_funcs.is_empty() {
                unknown_receiver_completions(source, receiver, prefix)
            } else {
                rank_api(table_funcs.iter(), prefix)
                    .into_iter()
                    .map(|f| api_completion(f, f.signature.to_owned()))
                    .collect()
            }
        }
        None => bare_completions(source, prefix),
    };

    items.truncate(MAX_COMPLETIONS);
    (!items.is_empty()).then_some(Completions {
        replace_start: start,
        prefix: prefix.to_owned(),
        items,
    })
}

/// Accept a completion: replace the typed prefix in `source` and return
/// the new cursor byte offset. Functions get `()` appended (cursor inside
/// when they take arguments, after when they don't), unless a `(` already
/// follows the cursor.
pub fn apply_completion(
    source: &mut String,
    cursor: usize,
    completions: &Completions,
    item: &Completion,
) -> usize {
    let start = completions.replace_start.min(source.len());
    let cursor = cursor.clamp(start, source.len());
    source.replace_range(start..cursor, &item.insert);
    let after_name = start + item.insert.len();
    if item.kind != CompletionKind::Function {
        return after_name;
    }
    if source[after_name..].starts_with('(') {
        return after_name + 1;
    }
    source.insert_str(after_name, "()");
    after_name + if item.takes_args { 1 } else { 2 }
}

/// Starter entry-point script for a new mod. Name/id are
/// sanitized for their context (comment, string, identifier)
/// so a manifest value can never inject Lua.
#[must_use]
pub fn entry_point_template(mod_id: &str, mod_name: &str) -> String {
    let comment_name: String = mod_name
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .collect();
    let string_name: String = mod_name
        .chars()
        .flat_map(|c| match c {
            '\\' => vec!['\\', '\\'],
            '"' => vec!['\\', '"'],
            '\n' => vec!['\\', 'n'],
            '\r' => vec!['\\', 'r'],
            c if c.is_control() => vec![' '],
            c => vec![c],
        })
        .collect();
    let mut ident: String = mod_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if ident.is_empty() || ident.starts_with(|c: char| c.is_ascii_digit()) {
        ident.insert(0, '_');
    }
    format!(
        "-- {comment_name} entry point. Runs once at startup, after Scripts/main.lua.\n\
         -- Load sibling modules with Script.LoadScript(\"Scripts/Mods/{mod_id}_example.lua\")\n\n\
         {ident} = {{}}\n\n\
         function {ident}.OnGameplayStarted()\n    \
         System.LogAlways(\"$5[{string_name}] gameplay started\")\nend\n\n\
         UIAction.RegisterEventSystemListener(\n    \
         {ident}, \"System\", \"OnGameplayStarted\", \"OnGameplayStarted\")\n"
    )
}

#[cfg(test)]
mod tests;
