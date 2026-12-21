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
}

impl LuaScript {
    #[must_use]
    pub fn is_entry_point(&self, mod_id: &str) -> bool {
        self.inner
            .eq_ignore_ascii_case(&format!("Scripts/Mods/{mod_id}.lua"))
    }
    pub fn read(&self) -> std::io::Result<String> {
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
            })
        },
        |pak, names| {
            names
                .into_iter()
                .map(|inner| LuaScript {
                    inner,
                    loose: None,
                    pak: Some(pak.to_path_buf()),
                })
                .collect()
        },
    );
    scripts.sort_by_cached_key(|s| s.inner.to_lowercase());
    scripts
}

/// `Script.LoadScript("...")` targets referenced by a script.
/// Lexer pass: refs inside comments, strings and long strings
/// are not refs, and the identifier must be whole
/// (`xLoadScript` does not count).
#[must_use]
pub fn load_script_refs(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut refs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if let Some((level, open_end)) = long_bracket_open(bytes, i + 2) {
                    i = long_bracket_close(source, open_end, level).unwrap_or(bytes.len());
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
            b'[' if long_bracket_open(bytes, i).is_some() => {
                let (level, open_end) = long_bracket_open(bytes, i).expect("checked above");
                i = long_bracket_close(source, open_end, level).unwrap_or(bytes.len());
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
    // Refs per script, keyed by lowercased inner path so the result
    // can be assembled in script order regardless of read order.
    let mut refs_by_inner: crate::util::FastMap<String, Vec<String>> =
        crate::util::FastMap::default();
    let mut pak_wanted: Vec<(PathBuf, crate::util::FastSet<String>)> = Vec::new();
    for script in scripts {
        if let Some(path) = &script.loose {
            if let Ok(text) = std::fs::read_to_string(path) {
                refs_by_inner.insert(script.inner.to_lowercase(), load_script_refs(&text));
            }
        } else if let Some(pak) = &script.pak {
            match pak_wanted.iter_mut().find(|(p, _)| p == pak) {
                Some((_, wanted)) => {
                    wanted.insert(script.inner.to_lowercase());
                }
                None => {
                    pak_wanted.push((
                        pak.clone(),
                        [script.inner.to_lowercase()].into_iter().collect(),
                    ));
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
            |name| wanted.contains(crate::util::lowercase_cow(name).as_ref()),
            |name, data| {
                // Most scripts never call LoadScript: skip the
                // lossy UTF-8 conversion for those entirely.
                let refs = if data
                    .windows(b"LoadScript".len())
                    .any(|w| w == b"LoadScript")
                {
                    load_script_refs(&String::from_utf8_lossy(data))
                } else {
                    Vec::new()
                };
                (name.to_lowercase(), refs)
            },
        );
        refs_by_inner.extend(found);
    }
    let mut missing: Vec<String> = Vec::new();
    let mut seen_missing: crate::util::FastSet<String> = crate::util::FastSet::default();
    for script in scripts {
        let Some(refs) = refs_by_inner.get(crate::util::lowercase_cow(&script.inner).as_ref())
        else {
            continue;
        };
        for r in refs {
            if !known.contains(crate::util::lowercase_cow(r).as_ref())
                && seen_missing.insert(r.clone())
            {
                missing.push(r.clone());
            }
        }
    }
    missing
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
                        Some(end) => i = end,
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
                    Some(end) => i = end,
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
/// and the offset just past the opening bracket.
fn long_bracket_open(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while bytes.get(j) == Some(&b'=') {
        j += 1;
    }
    (bytes.get(j) == Some(&b'[')).then(|| (j - i - 1, j + 1))
}

fn long_bracket_close(source: &str, from: usize, level: usize) -> Option<usize> {
    let close = format!("]{}]", "=".repeat(level));
    source[from..]
        .find(&close)
        .map(|end| from + end + close.len())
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
                    Some(end) if end <= limit => Ok(end),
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
                Some(end) if end <= limit => Ok(end),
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
fn defined_identifiers<'a>(source: &'a str) -> (Vec<String>, Vec<(String, String)>) {
    let tokens = ident_tokens(source);
    let bytes = source.as_bytes();
    let mut bare: Vec<String> = Vec::new();
    let mut members: Vec<(String, String)> = Vec::new();
    // Dedup sets borrowing the source: linear `contains` over
    // the output Vecs made this O(n^2) on files defining
    // thousands of identifiers (completions run per keystroke).
    let mut bare_seen: crate::util::FastSet<&str> = crate::util::FastSet::default();
    let mut member_seen: crate::util::FastSet<(&str, &str)> = crate::util::FastSet::default();
    let mut push_bare = |name: &'a str, bare: &mut Vec<String>| {
        if !LUA_KEYWORDS.contains(&name) && bare_seen.insert(name) {
            bare.push(name.to_owned());
        }
    };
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
                            if member_seen.insert((receiver, m)) {
                                members.push((receiver.to_owned(), m.to_owned()));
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
                    && member_seen.insert((receiver, name))
                {
                    members.push((receiver.to_owned(), name.to_owned()));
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
    let (_, members) = defined_identifiers(source);
    let mut member_names: Vec<&str> = members
        .iter()
        .filter(|(r, _)| r == receiver)
        .map(|(_, m)| m.as_str())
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
            .into_iter()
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
    let (bare, _) = defined_identifiers(source);
    items.extend(group(
        bare.iter().map(String::as_str),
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
mod tests {
    use super::*;

    #[test]
    fn unedited_read_write_is_byte_exact() {
        // BOM + CRLF + no trailing newline: the editor holds
        // the exact String and save writes its bytes, so an
        // unedited save reproduces the file byte-for-byte.
        let dir = crate::util::temp_dir("lua-byte-exact");
        std::fs::create_dir_all(&dir).unwrap();
        let original = "\u{feff}print('hi')\r\nprint('bye')";
        std::fs::write(dir.join("x.lua"), original).unwrap();
        let script = LuaScript {
            inner: "Scripts/x.lua".into(),
            loose: Some(dir.join("x.lua")),
            pak: None,
        };
        let text = script.read().unwrap();
        assert_eq!(text, original);
        crate::util::write_atomic(&dir.join("x.lua"), text.as_bytes()).unwrap();
        assert_eq!(
            std::fs::read(dir.join("x.lua")).unwrap(),
            original.as_bytes()
        );
        // Non-UTF8 loose script: read refuses instead of
        // lossy-mangling it into the editor.
        std::fs::write(dir.join("bad.lua"), [0xE9, b'\n']).unwrap();
        let bad = LuaScript {
            inner: "Scripts/bad.lua".into(),
            loose: Some(dir.join("bad.lua")),
            pak: None,
        };
        bad.read().unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pak_script_read_is_strict_utf8() {
        let dir = crate::util::temp_dir("lua-utf8");
        std::fs::create_dir_all(&dir).unwrap();
        let pak = dir.join("Scripts.pak");
        crate::pak::write_pak(
            &pak,
            &[
                ("Scripts/good.lua".into(), b"print('hi')\r\n".to_vec()),
                ("Scripts/bad.lua".into(), vec![0xE9, b'\n']),
            ],
        )
        .unwrap();
        let good = LuaScript {
            inner: "Scripts/good.lua".into(),
            loose: None,
            pak: Some(pak.clone()),
        };
        assert_eq!(good.read().unwrap(), "print('hi')\r\n");
        let bad = LuaScript {
            inner: "Scripts/bad.lua".into(),
            loose: None,
            pak: Some(pak),
        };
        let err = bad.read().unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refs_and_syntax() {
        let src = "Script.LoadScript(\"Scripts/Mods/my_mod_a.lua\")\n\
                   Script.LoadScript( 'Scripts\\Mods\\my_mod_b.lua' )\n\
                   local x = \"LoadScript(not a ref)\"";
        // the string literal also matches textually; both real refs found
        let refs = load_script_refs(src);
        assert!(refs.contains(&"Scripts/Mods/my_mod_a.lua".to_owned()));
        assert!(refs.contains(&"Scripts/Mods/my_mod_b.lua".to_owned()));

        assert!(syntax_problems("function f() if x then return 1 end end").is_empty());
        assert!(syntax_problems("-- comment with end\nlocal s = 'end'").is_empty());
        assert!(!syntax_problems("function f()").is_empty());
        assert!(!syntax_problems("end").is_empty());
        assert!(!syntax_problems("local s = \"oops").is_empty());
        assert!(syntax_problems("repeat local x = 1 until x").is_empty());
        assert!(syntax_problems("while true do break end").is_empty());
        assert!(syntax_problems("for i = 1, 3 do print(i) end").is_empty());
        assert!(syntax_problems("do local x = 1 end").is_empty());
        assert!(syntax_problems("for i = 1, 3 do while x do break end end").is_empty());
        assert!(syntax_problems(entry_point_template("my_mod", "My Mod").as_str()).is_empty());
    }

    #[test]
    fn syntax_vanilla_forms_are_not_false_positives() {
        // Backslash-CRLF line continuation (vanilla player.lua).
        assert!(syntax_problems("local s = \"a\\\r\nb\"\r\n").is_empty());
        assert!(syntax_problems("local s = \"a\\\nb\"").is_empty());
        assert!(syntax_problems("local s = \"a\\\rb\"").is_empty());
        // Long brackets with levels, strings and comments.
        assert!(syntax_problems("local s = [==[a ]] \"quoted\" ]==]").is_empty());
        assert!(syntax_problems("--[==[ \"quoted\" ]] still comment ]==]\nlocal x = 1").is_empty());
        assert!(syntax_problems("--[[ \"quoted\" ]]\nlocal x = 1").is_empty());
        // BOM + shebang.
        assert!(syntax_problems("\u{feff}#!/usr/bin/lua\nlocal x = 'y'").is_empty());
        // Real errors still reported, with position.
        let p = syntax_problem_details("local a = 1\nlocal s = \"oops\n");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].message, "unterminated string");
        assert_eq!((p[0].line, p[0].column), (2, 11));
        let p = syntax_problem_details("function f()\n");
        assert_eq!((p[0].line, p[0].column), (1, 1));
        assert!(!syntax_problem_details("local s = [==[oops ]]").is_empty());
    }

    #[test]
    fn normalize_line_endings_lf_and_no_bom() {
        assert_eq!(normalize_line_endings("\u{feff}a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_line_endings("a\nb"), "a\nb");
    }

    fn complete_at(src: &str) -> Option<Completions> {
        completions(src, src.len())
    }

    fn inserts(c: &Completions) -> Vec<&str> {
        c.items.iter().map(|i| i.insert.as_str()).collect()
    }

    #[test]
    fn complete_table_and_keyword_and_local() {
        let c = complete_at("Sys").unwrap();
        assert_eq!(inserts(&c), ["System"]);
        assert_eq!(c.items[0].kind, CompletionKind::Table);
        assert_eq!(c.replace_start, 0);

        let c = complete_at("local my_thing = 1\nmy_").unwrap();
        assert_eq!(inserts(&c), ["my_thing"]);
        assert_eq!(c.items[0].kind, CompletionKind::Identifier);

        let c = complete_at("fun").unwrap();
        assert!(inserts(&c).contains(&"function"));

        let c = complete_at("pri").unwrap();
        assert_eq!(inserts(&c), ["print"]);
        assert!(c.items[0].takes_args);

        // too short, exact word, and number literal: no popup
        assert!(complete_at("S").is_none());
        assert!(complete_at("System").is_none());
        assert!(complete_at("local x = 12").is_none());
        assert!(complete_at("local x = ").is_none());
    }

    #[test]
    fn complete_api_table_members() {
        let c = complete_at("System.Log").unwrap();
        // ranked by usage: LogAlways (90) before Log (80); the exact
        // typed word "Log" does not complete to itself
        assert_eq!(inserts(&c), ["LogAlways"]);
        assert_eq!(c.replace_start, "System.".len());
        assert_eq!(c.items[0].detail, "System.LogAlways(message)");
        assert!(c.items[0].takes_args);

        let c = complete_at("System.").unwrap();
        assert!(inserts(&c).contains(&"AddCCommand"));
        assert!(inserts(&c).contains(&"LogAlways"));

        // case-insensitive prefix still matches
        let c = complete_at("System.loga").unwrap();
        assert_eq!(inserts(&c), ["LogAlways"]);

        assert!(complete_at("System.Nope").is_none());
    }

    #[test]
    fn complete_unknown_receiver_methods_and_members() {
        let src = "my_mod = {}\nfunction my_mod.OnGameplayStarted() end\nmy_mod.On";
        let c = complete_at(src).unwrap();
        assert_eq!(inserts(&c)[0], "OnGameplayStarted");
        assert!(c.items[0].detail.contains("defined in this file"));

        // colon receiver: method names across all API tables
        let c = complete_at("entity:Log").unwrap();
        assert!(inserts(&c).contains(&"LogAlways"));

        let c = complete_at("thing:Reg").unwrap();
        assert!(inserts(&c).contains(&"RegisterEventSystemListener"));

        // object-type methods extracted from vanilla colon calls
        let c = complete_at("soul:AddBu").unwrap();
        assert_eq!(inserts(&c), ["AddBuff"]);
        assert_eq!(c.items[0].detail, "soul:AddBuff(arg1)");
    }

    #[test]
    fn no_completion_in_strings_or_comments() {
        assert!(complete_at("local s = \"Sys").is_none());
        assert!(complete_at("-- Sys").is_none());
        assert!(complete_at("--[[ Sys").is_none());
        assert!(complete_at("local s = [[Sys").is_none());
        // after the string/comment ends, completion works again
        assert!(complete_at("local s = \"x\" Sys").is_some());
        assert!(complete_at("-- note\nSys").is_some());
        assert!(complete_at("local s = [[x]] Sys").is_some());
    }

    #[test]
    fn completion_cursor_mid_word_and_unicode() {
        let src = "System.LogAlways";
        let c = completions(src, "System.Log".len()).unwrap();
        assert_eq!(c.prefix, "Log");
        assert_eq!(inserts(&c), ["LogAlways"]);

        let src = "-- árvíztűrő\nSys";
        let c = complete_at(src).unwrap();
        assert_eq!(inserts(&c), ["System"]);
    }

    #[test]
    fn apply_completion_places_cursor() {
        let mut src = "System.Log".to_owned();
        let c = completions(&src, src.len()).unwrap();
        let end = src.len();
        let cursor = apply_completion(&mut src, end, &c, &c.items[0].clone());
        assert_eq!(src, "System.LogAlways()");
        assert_eq!(cursor, src.len() - 1);

        // existing parens are reused
        let mut src = "System.Log(\"x\")".to_owned();
        let at = "System.Log".len();
        let c = completions(&src, at).unwrap();
        let cursor = apply_completion(&mut src, at, &c, &c.items[0].clone());
        assert_eq!(src, "System.LogAlways(\"x\")");
        assert_eq!(cursor, "System.LogAlways(".len());

        // tables insert bare, ready for the user to type the dot
        let mut src = "Sys".to_owned();
        let c = completions(&src, src.len()).unwrap();
        let end = src.len();
        let cursor = apply_completion(&mut src, end, &c, &c.items[0].clone());
        assert_eq!(src, "System");
        assert_eq!(cursor, src.len());
    }

    #[test]
    fn collect_loose_and_pak_scripts() {
        let dir = crate::util::temp_dir("lua");
        let scripts_dir = dir.join("Data/Scripts/Mods");
        std::fs::create_dir_all(&scripts_dir).unwrap();
        std::fs::write(scripts_dir.join("my_mod.lua"), "-- entry").unwrap();
        crate::pak::write_pak(
            &dir.join("Data/my_mod.pak"),
            &[
                ("Scripts/Mods/my_mod.lua".into(), b"-- pak copy".to_vec()),
                ("Scripts/Mods/my_mod_extra.lua".into(), b"-- extra".to_vec()),
                ("Libs/Tables/perk.xml".into(), b"<x/>".to_vec()),
            ],
        )
        .unwrap();
        let scripts = collect_scripts(&dir);
        assert_eq!(scripts.len(), 2);
        let entry = scripts.iter().find(|s| s.is_entry_point("my_mod")).unwrap();
        assert!(entry.loose.is_some(), "loose wins over pak");
        assert_eq!(entry.read().unwrap(), "-- entry");
        let extra = scripts
            .iter()
            .find(|s| !s.is_entry_point("my_mod"))
            .unwrap();
        assert_eq!(extra.read().unwrap(), "-- extra");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn missing_refs_bulk_reads_pak_and_loose() {
        let dir = crate::util::temp_dir("lua-missing");
        let scripts_dir = dir.join("Data/Scripts/Mods");
        std::fs::create_dir_all(&scripts_dir).unwrap();
        // Loose entry shadows the pak copy: only the loose refs count.
        std::fs::write(
            scripts_dir.join("my_mod.lua"),
            "Script.LoadScript(\"Scripts/Mods/my_mod_extra.lua\")\
             Script.LoadScript(\"Scripts/Mods/gone.lua\")",
        )
        .unwrap();
        crate::pak::write_pak(
            &dir.join("Data/my_mod.pak"),
            &[
                (
                    "Scripts/Mods/my_mod.lua".into(),
                    b"Script.LoadScript(\"Scripts/Mods/pak_only_gone.lua\")".to_vec(),
                ),
                (
                    "Scripts/Mods/my_mod_extra.lua".into(),
                    b"Script.LoadScript('Scripts\\Mods\\also_gone.lua')\
                      Script.LoadScript(\"Scripts/Mods/gone.lua\")"
                        .to_vec(),
                ),
            ],
        )
        .unwrap();
        let scripts = collect_scripts(&dir);
        let known: std::collections::HashSet<String> =
            scripts.iter().map(|s| s.inner.to_lowercase()).collect();
        assert_eq!(
            missing_load_script_refs(&scripts, &known),
            ["Scripts/Mods/gone.lua", "Scripts/Mods/also_gone.lua"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
