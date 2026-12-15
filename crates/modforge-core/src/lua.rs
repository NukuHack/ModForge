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
        if let Some(pak) = &self.pak {
            let entries = crate::pak::read_entries_filtered(pak, |name| {
                name.eq_ignore_ascii_case(&self.inner)
            })
            .map_err(std::io::Error::other)?;
            if let Some(entry) = entries.into_iter().next() {
                return Ok(String::from_utf8_lossy(&entry.data).into_owned());
            }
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
    let data = mod_folder.join("Data");
    let mut scripts: Vec<LuaScript> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    let _ = crate::pak::collect_files(&data, &data, &mut files);
    files.sort();
    for file in &files {
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
        {
            if let Ok(rel) = file.strip_prefix(&data) {
                let inner = rel.to_string_lossy().replace('\\', "/");
                if seen.insert(inner.to_lowercase()) {
                    scripts.push(LuaScript {
                        inner,
                        loose: Some(file.clone()),
                        pak: None,
                    });
                }
            }
        }
    }
    for file in &files {
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
            && file.parent() == Some(data.as_path())
        {
            if let Ok(names) = crate::pak::entry_names(file) {
                for name in names {
                    if crate::util::ends_with_ignore_case(&name, ".lua")
                        && seen.insert(name.to_lowercase())
                    {
                        scripts.push(LuaScript {
                            inner: name,
                            loose: None,
                            pak: Some(file.clone()),
                        });
                    }
                }
            }
        }
    }
    scripts.sort_by_key(|s| s.inner.to_lowercase());
    scripts
}

/// `Script.LoadScript("...")` targets referenced by a script.
#[must_use]
pub fn load_script_refs(source: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for (i, _) in source.match_indices("LoadScript") {
        let rest = &source[i + "LoadScript".len()..];
        let rest = rest.trim_start();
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
    refs
}

/// Cheap syntax sanity: unterminated strings/comments and unbalanced
/// block keywords. Not a full parser — catches the common breakage.
#[must_use]
pub fn syntax_problems(source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut depth: i32 = 0;
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if bytes.get(i + 2) == Some(&b'[') && bytes.get(i + 3) == Some(&b'[') {
                    if let Some(end) = source[i + 4..].find("]]") {
                        i += 4 + end + 2;
                    } else {
                        problems.push("unterminated block comment".to_owned());
                        return problems;
                    }
                } else {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'\n' => break,
                        c if c == quote => {
                            closed = true;
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                if !closed {
                    problems.push("unterminated string".to_owned());
                    return problems;
                }
                i += 1;
            }
            b'[' if bytes.get(i + 1) == Some(&b'[') => {
                if let Some(end) = source[i + 2..].find("]]") {
                    i += 2 + end + 2;
                } else {
                    problems.push("unterminated long string".to_owned());
                    return problems;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                match &source[start..i] {
                    "function" | "if" | "do" | "repeat" => depth += 1,
                    "end" | "until" => depth -= 1,
                    _ => {}
                }
                if depth < 0 {
                    problems.push(format!("unexpected 'end' at byte {start}"));
                    return problems;
                }
            }
            _ => i += 1,
        }
    }
    if depth != 0 {
        problems.push(format!("unbalanced blocks: {depth} unclosed"));
    }
    problems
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

/// True when `source[..cursor]` ends inside a string or comment, where
/// completing identifiers makes no sense.
fn in_string_or_comment(source: &str, cursor: usize) -> bool {
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < cursor {
        match bytes[i] {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if let Some((level, open_end)) = long_bracket_open(bytes, i + 2) {
                    match long_bracket_close(source, open_end, level) {
                        Some(end) if end <= cursor => i = end,
                        _ => return true,
                    }
                } else {
                    match source[i..cursor].find('\n') {
                        Some(nl) => i += nl + 1,
                        None => return true,
                    }
                }
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                let mut closed = false;
                while i < cursor {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'\n' => break,
                        c if c == quote => {
                            closed = true;
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                if !closed {
                    return true;
                }
                i += 1;
            }
            b'[' => match long_bracket_open(bytes, i) {
                Some((level, open_end)) => match long_bracket_close(source, open_end, level) {
                    Some(end) if end <= cursor => i = end,
                    _ => return true,
                },
                None => i += 1,
            },
            _ => i += 1,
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
                i = (i + 1).min(bytes.len());
            }
            b'[' => match long_bracket_open(bytes, i) {
                Some((level, open_end)) => {
                    i = long_bracket_close(source, open_end, level).unwrap_or(bytes.len());
                }
                None => i += 1,
            },
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                tokens.push((start, i, &source[start..i]));
            }
            _ => i += 1,
        }
    }
    tokens
}

/// Identifiers a file defines: bare names (`local x`, `function f`,
/// top-level `x =`) and members (`function t.f`, `t.f =`).
fn defined_identifiers(source: &str) -> (Vec<String>, Vec<(String, String)>) {
    let tokens = ident_tokens(source);
    let bytes = source.as_bytes();
    let mut bare: Vec<String> = Vec::new();
    let mut members: Vec<(String, String)> = Vec::new();
    let mut push_bare = |name: &str| {
        if !LUA_KEYWORDS.contains(&name) && !bare.iter().any(|b| b == name) {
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
                    push_bare(tok);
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
                            push_bare(first);
                            let pair = (receiver.to_owned(), m.to_owned());
                            if !members.contains(&pair) {
                                members.push(pair);
                            }
                        }
                        None => push_bare(first),
                    }
                }
            }
            _ => {
                // t.f = ... / top-level x = ...
                if next_byte(end) == Some(b'=')
                    && bytes.get(end + 1) != Some(&b'=')
                    && prev_byte(start) != Some(b'.')
                    && prev_byte(start) != Some(b':')
                {
                    let at_line_start = bytes[..start]
                        .iter()
                        .rev()
                        .take_while(|c| **c == b' ' || **c == b'\t')
                        .count()
                        == start
                        || bytes[..start]
                            .iter()
                            .rev()
                            .find(|c| **c != b' ' && **c != b'\t')
                            .is_some_and(|c| *c == b'\n');
                    if at_line_start {
                        push_bare(name);
                    }
                }
                if prev_byte(start) == Some(b'.') {
                    if let Some(&(_, _, receiver)) = idx.checked_sub(1).and_then(|p| tokens.get(p))
                    {
                        if next_byte(end) == Some(b'=')
                            && !members.iter().any(|(r, m)| r == receiver && m == name)
                        {
                            members.push((receiver.to_owned(), name.to_owned()));
                        }
                    }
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
        return None;
    }
    if name.starts_with(prefix) {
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
    items.extend(member_names.into_iter().map(|m| Completion {
        insert: m.to_owned(),
        detail: format!("{receiver}.{m} (defined in this file)"),
        summary: String::new(),
        kind: CompletionKind::Function,
        takes_args: true,
    }));
    let ranked = rank_api(crate::lua_api::API_FUNCTIONS.iter(), prefix);
    let mut seen: Vec<&str> = Vec::new();
    for f in ranked {
        if seen.contains(&f.name) || items.iter().any(|i| i.insert == f.name) {
            continue;
        }
        seen.push(f.name);
        let tables = crate::lua_api::API_FUNCTIONS
            .iter()
            .filter(|g| g.name == f.name)
            .count();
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
    let mut items: Vec<Completion> = Vec::new();
    let mut tables: Vec<Completion> = crate::lua_api::api_tables()
        .into_iter()
        .chain(crate::lua_api::STDLIB_TABLES.iter().copied())
        .filter(|t| match_score(t, prefix).is_some())
        .map(|t| Completion {
            insert: t.to_owned(),
            detail: if crate::lua_api::STDLIB_TABLES.contains(&t) {
                "Lua standard library".to_owned()
            } else {
                format!("{t}.* — KCD2 Lua API table")
            },
            summary: String::new(),
            kind: CompletionKind::Table,
            takes_args: false,
        })
        .collect();
    tables.sort_by(|a, b| a.insert.cmp(&b.insert));
    tables.dedup_by(|a, b| a.insert == b.insert);
    items.extend(tables);

    let (bare, _) = defined_identifiers(source);
    let mut idents: Vec<Completion> = bare
        .iter()
        .filter(|n| match_score(n, prefix).is_some())
        .map(|n| Completion {
            insert: n.clone(),
            detail: "defined in this file".to_owned(),
            summary: String::new(),
            kind: CompletionKind::Identifier,
            takes_args: false,
        })
        .collect();
    idents.sort_by(|a, b| a.insert.cmp(&b.insert));
    items.extend(idents);

    let mut globals: Vec<Completion> = LUA_GLOBALS
        .iter()
        .filter(|g| match_score(g, prefix).is_some())
        .map(|g| Completion {
            insert: (*g).to_owned(),
            detail: format!("{g}(...) — Lua standard library"),
            summary: String::new(),
            kind: CompletionKind::Function,
            takes_args: true,
        })
        .collect();
    globals.sort_by(|a, b| a.insert.cmp(&b.insert));
    items.extend(globals);

    let mut keywords: Vec<Completion> = LUA_KEYWORDS
        .iter()
        .filter(|k| match_score(k, prefix).is_some())
        .map(|k| Completion {
            insert: (*k).to_owned(),
            detail: "Lua keyword".to_owned(),
            summary: String::new(),
            kind: CompletionKind::Keyword,
            takes_args: false,
        })
        .collect();
    keywords.sort_by(|a, b| a.insert.cmp(&b.insert));
    items.extend(keywords);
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
    if items.is_empty() {
        None
    } else {
        Some(Completions {
            replace_start: start,
            prefix: prefix.to_owned(),
            items,
        })
    }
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
    if item.takes_args {
        after_name + 1
    } else {
        after_name + 2
    }
}

/// Starter entry-point script for a new mod.
#[must_use]
pub fn entry_point_template(mod_id: &str, mod_name: &str) -> String {
    format!(
        "-- {mod_name} entry point. Runs once at startup, after Scripts/main.lua.\n\
         -- Load sibling modules with Script.LoadScript(\"Scripts/Mods/{mod_id}_example.lua\")\n\n\
         {mod_id} = {{}}\n\n\
         function {mod_id}.OnGameplayStarted()\n    \
         System.LogAlways(\"$5[{mod_name}] gameplay started\")\nend\n\n\
         UIAction.RegisterEventSystemListener(\n    \
         {mod_id}, \"System\", \"OnGameplayStarted\", \"OnGameplayStarted\")\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let dir = std::env::temp_dir().join(format!("modforge-lua-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
}
