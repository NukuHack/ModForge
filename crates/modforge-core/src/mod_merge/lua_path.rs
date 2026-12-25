//! Hardcoded source-mod references in shipped Lua scripts.
//!
//! A source script that builds paths from its old folder
//! (`mods/armdayperk/modsettings.cfg`) breaks in the merged
//! mod: that folder is not the merged mod. Detection scans
//! **string literals only** (short and long-bracket) in every
//! shipped `Data/**/*.lua` copy, aggregated per script and
//! source mod id:
//!
//! - an exact `mods/<old>/` path inside one literal
//!   (case-insensitive, `/` or `\` separators) is the one
//!   form the user may force-override to
//!   `mods/<merged>/`, per warning, opt-in;
//! - any other bounded mention of the source mod id in a
//!   literal warns only — it may be a path/name built for
//!   the old folder, or something harmless like a log tag
//!   or table name, so it is never rewritten;
//! - a mention inside a `..` concatenation chain (or split
//!   across the chain's literals, `"mods/arm".."dayperk/"`)
//!   is a *possible* fragment reference: warn-only, check
//!   by hand. A reference built from a variable
//!   (`"mods/"..id.."/"`) has no literal to find and is
//!   not detected.
//!
//! Comments and code outside literals are never scanned
//! and never rewritten: a comment mentioning the old path
//! is documentation, and an identifier named after the mod
//! (its global table) must keep its name for other scripts
//! to find it. `<old>.lua` filename references do not
//! warn either — that entry script ships at the same inner
//! path — and neither do longer names containing the id
//! (`<old>_weapons.lua`, `perk__<old>.xml`). Mentions of a
//! 1–2 character mod id are suppressed as noise; its exact
//! `mods/<old>/` path still warns.

use super::{Choice, ConflictKey, LooseCopy, LooseCopyKind, Run};
use crate::model::ModData;
use std::collections::HashMap;
use std::ops::Range;

/// One shipped script's references to one source mod id,
/// for the merge page's warning surface. Also present as
/// a plain string in the plan/provenance warnings
/// (`message`); the structured form carries the counts
/// and the opt-in override key.
#[derive(Debug, Clone)]
pub struct LuaPathWarning {
    /// Key for [`Choice::ForceLuaPathOverride`] in the
    /// choices map given to `build` (per warning opt-in).
    pub key: ConflictKey,
    /// Selection index of the source mod whose id is
    /// referenced (first source with that id).
    pub mod_index: usize,
    pub old_id: String,
    /// Shipped script dest inside `Data/`, `/` separators.
    pub script: String,
    /// Exact `mods/<old>/` paths in string literals:
    /// the replacements a force override would make.
    pub exact_paths: usize,
    /// Other bounded mentions of the id in literals.
    /// Warn-only, never rewritten.
    pub other_mentions: usize,
    /// Possible references built from concatenated
    /// literal fragments. Warn-only, never rewritten.
    pub possible_fragments: usize,
    pub message: String,
}

impl LuaPathWarning {
    /// A force override has something exact to rewrite.
    #[must_use]
    pub const fn overridable(&self) -> bool {
        self.exact_paths > 0
    }
}

/// Counts from scanning one script for one source mod id.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct LuaRefScan {
    exact: usize,
    mentions: usize,
    fragments: usize,
}

impl LuaRefScan {
    const fn total(&self) -> usize {
        self.exact + self.mentions + self.fragments
    }
}

/// One lexed piece of a Lua script: a string literal's
/// content range (quotes/brackets excluded; `long` for
/// `[[...]]`, whose backslashes are literal), the `..`
/// concat operator, or anything else. Comments produce no
/// token, so they neither warn nor break a concat chain.
enum Tok {
    Lit(Range<usize>, bool),
    Concat,
    Other,
}

/// If a long bracket (`[[`, `[==[`, ...) opens at `i`,
/// returns its level and the offset just past it.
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

fn long_bracket_close(source: &str, from: usize, level: usize) -> Option<(usize, usize)> {
    let close = format!("]{}]", "=".repeat(level));
    source[from..]
        .find(&close)
        .map(|end| (from + end, from + end + close.len()))
}

fn lua_tokens(source: &str) -> Vec<Tok> {
    let bytes = source.as_bytes();
    let mut toks: Vec<Tok> = Vec::new();
    let push_other = |toks: &mut Vec<Tok>| {
        if !matches!(toks.last(), Some(Tok::Other)) {
            toks.push(Tok::Other);
        }
    };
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
    while i < bytes.len() {
        match bytes[i] {
            // Comment (line or long-bracket): skipped whole.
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
                let start = i + 1;
                i += 1;
                let mut closed = None;
                while i < bytes.len() {
                    match bytes[i] {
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
                            closed = Some(i);
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                if let Some(end) = closed {
                    toks.push(Tok::Lit(start..end, false));
                } else {
                    // Unterminated string: broken script,
                    // the rest is not trustworthy literals.
                    push_other(&mut toks);
                    break;
                }
            }
            b'[' if long_bracket_open(bytes, i).is_some() => {
                let (level, open_end) =
                    long_bracket_open(bytes, i).expect("checked in the match guard");
                if let Some((content_end, end)) = long_bracket_close(source, open_end, level) {
                    toks.push(Tok::Lit(open_end..content_end, true));
                    i = end;
                } else {
                    push_other(&mut toks);
                    break;
                }
            }
            // `..` concat, but not the `...` vararg.
            b'.' if bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) != Some(&b'.') => {
                toks.push(Tok::Concat);
                i += 2;
            }
            // Whitespace is transparent, like comments: a
            // concat chain is `lit .. lit` with spacing.
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                push_other(&mut toks);
                i += 1;
            }
        }
    }
    toks
}

/// Literal chains: each maximal `lit (.. lit)*` run, as
/// (content range, long-bracket) pairs. A lone literal is
/// a chain of one.
fn literal_chains(source: &str) -> Vec<Vec<(Range<usize>, bool)>> {
    let toks = lua_tokens(source);
    let mut chains = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Lit(range, long) = &toks[i] {
            let mut chain = vec![(range.clone(), *long)];
            i += 1;
            while matches!(toks.get(i), Some(Tok::Concat))
                && matches!(toks.get(i + 1), Some(Tok::Lit(..)))
            {
                if let Some(Tok::Lit(range, long)) = toks.get(i + 1) {
                    chain.push((range.clone(), *long));
                }
                i += 2;
            }
            chains.push(chain);
        } else {
            i += 1;
        }
    }
    chains
}

/// Length of the path-separator run at `pos`, 0 if none.
/// In a short string a backslash separator is written
/// escaped (`mods\\<old>\\`), so only `\\` pairs count;
/// in a long string (and in joined chain text, where the
/// distinction no longer matters for counting) any run of
/// `/`/`\` counts. Mixed `/` + `\\` runs are one separator.
fn separator_len(bytes: &[u8], mut pos: usize, escaped_backslash: bool) -> usize {
    let start = pos;
    loop {
        match bytes.get(pos) {
            Some(b'/') => pos += 1,
            Some(b'\\') if !escaped_backslash => pos += 1,
            Some(b'\\') if bytes.get(pos + 1) == Some(&b'\\') => pos += 2,
            _ => break,
        }
    }
    pos - start
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Spans of the `<old>` segment of every exact
/// `mods/<old>/` path in `content` (case-insensitive;
/// `mods` must not be glued to a longer name, so
/// `xmods/<old>/` is only a mention). The span is what
/// the override replaces, leaving the `mods` casing and
/// separator style untouched.
fn exact_id_spans(content: &str, old: &str, escaped_backslash: bool) -> Vec<Range<usize>> {
    let bytes = content.as_bytes();
    let lower = content.to_ascii_lowercase();
    let old_lower = old.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("mods") {
        let start = from + rel;
        from = start + 4;
        let glued = content[..start].chars().next_back().is_some_and(ident_char);
        if glued {
            continue;
        }
        let sep = separator_len(bytes, start + 4, escaped_backslash);
        if sep == 0 {
            continue;
        }
        let id_start = start + 4 + sep;
        if !lower[id_start..].starts_with(&old_lower) {
            continue;
        }
        let id_end = id_start + old_lower.len();
        if separator_len(bytes, id_end, escaped_backslash) == 0 {
            continue;
        }
        spans.push(id_start..id_end);
        from = id_end;
    }
    spans
}

/// Bounded mentions of `old` in `content` outside the
/// `exclude` spans (the exact paths' id segments):
/// neighbours must not be identifier characters, so
/// `<old>_weapons`, `my<old>` and `perk__<old>` do not
/// count, and an `<old>.lua` filename reference does not
/// either (that script ships at the same inner path).
fn mention_spans(content: &str, old: &str, exclude: &[Range<usize>]) -> Vec<Range<usize>> {
    let lower = content.to_ascii_lowercase();
    let old_lower = old.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(rel) = lower[from..].find(&old_lower) {
        let start = from + rel;
        let end = start + old_lower.len();
        from = end;
        if exclude.iter().any(|s| start < s.end && s.start < end) {
            continue;
        }
        let before_ok = !content[..start].chars().next_back().is_some_and(ident_char);
        let after_ok = !content[end..].chars().next().is_some_and(ident_char);
        let lua_filename = lower[end..].starts_with(".lua")
            && !content[end + 4..].chars().next().is_some_and(ident_char);
        if before_ok && after_ok && !lua_filename {
            spans.push(start..end);
        }
    }
    spans
}

/// Scan one script's string literals for references to
/// `old` (see the module docs for what counts).
fn scan_lua_mod_refs(source: &str, old: &str) -> LuaRefScan {
    let mut scan = LuaRefScan::default();
    if old.is_empty() {
        return scan;
    }
    // 1–2 char ids occur as bounded tokens everywhere;
    // only their exact path (and a split exact path) is
    // unambiguous enough to warn about.
    let mentions_count = old.chars().count() >= 3;
    for chain in literal_chains(source) {
        let mut literal_exact = 0;
        let mut joined = String::new();
        for (range, long) in &chain {
            let content = &source[range.clone()];
            literal_exact += exact_id_spans(content, old, !long).len();
            joined.push_str(content);
        }
        // The joined chain text sees references no single
        // literal holds whole (split across fragments)
        // and drops ones the concatenation actually
        // extends into a different name (`"<old>".."2"`).
        let joined_exact = exact_id_spans(&joined, old, false);
        let joined_mentions = if mentions_count {
            mention_spans(&joined, old, &joined_exact).len()
        } else {
            0
        };
        scan.exact += literal_exact;
        let rest = (joined_exact.len() + joined_mentions).saturating_sub(literal_exact);
        if chain.len() > 1 || !mentions_count {
            scan.fragments += rest;
        } else {
            scan.mentions += rest;
        }
    }
    scan
}

/// Rewrite exact `mods/<old>/` to `mods/<new>/` inside
/// string literals only, returning the new text and the
/// replacement count. Everything else — comments, code,
/// other mentions, separator style, `mods` casing — is
/// byte-identical.
fn rewrite_lua_mod_path(source: &str, old: &str, new: &str) -> (String, usize) {
    if old.is_empty() || new.is_empty() || old.eq_ignore_ascii_case(new) {
        return (source.to_owned(), 0);
    }
    let mut spans: Vec<Range<usize>> = Vec::new();
    for chain in literal_chains(source) {
        for (range, long) in &chain {
            for span in exact_id_spans(&source[range.clone()], old, !long) {
                spans.push(range.start + span.start..range.start + span.end);
            }
        }
    }
    if spans.is_empty() {
        return (source.to_owned(), 0);
    }
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for span in &spans {
        out.push_str(&source[at..span.start]);
        out.push_str(new);
        at = span.end;
    }
    out.push_str(&source[at..]);
    (out, spans.len())
}

/// The warn-only tail shared by the non-overridden
/// messages: what else was found that no override touches.
fn extra_refs_note(scan: LuaRefScan, old: &str) -> String {
    let mut parts = Vec::new();
    if scan.mentions > 0 {
        parts.push(format!(
            "mentions '{old}' elsewhere in string literals ({}×)",
            scan.mentions
        ));
    }
    if scan.fragments > 0 {
        parts.push(format!(
            "builds a possible '{old}' reference from concatenated string fragments ({}×)",
            scan.fragments
        ));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(
            "; it also {}, which an override does not rewrite — check those by hand",
            parts.join(" and ")
        )
    }
}

fn warning_message(script: &str, old: &str, scan: LuaRefScan) -> String {
    if scan.exact > 0 {
        format!(
            "script {script} hardcodes its old mod path 'mods/{old}/…' ({}× in string literals) — that folder is not the merged mod, so paths built from it (e.g. modsettings.cfg) will not resolve; shipped unchanged unless you force-override it to the merged mod's path on the merge page{}",
            scan.exact,
            extra_refs_note(scan, old)
        )
    } else if scan.fragments > 0 && scan.mentions == 0 {
        format!(
            "script {script} builds a possible reference to source mod id '{old}' from concatenated string fragments ({}×) — that may build a path into the old mod folder, which is not the merged mod; shipped unchanged (warn-only: only an exact 'mods/{old}/' path in one literal can be force-overridden)",
            scan.fragments
        )
    } else {
        format!(
            "script {script} mentions source mod id '{old}' in string literals ({}×) — that may be a path or name built for the old mod folder, or something harmless like a log tag or table name; shipped unchanged (warn-only: only an exact 'mods/{old}/' path can be force-overridden){}",
            scan.mentions,
            if scan.fragments > 0 {
                format!(
                    "; it also builds a possible '{old}' reference from concatenated fragments ({}×)",
                    scan.fragments
                )
            } else {
                String::new()
            }
        )
    }
}

/// Scan every shipped `Data/**/*.lua` copy for source-mod
/// references, record one warning per (script, old id),
/// and apply the user's per-warning force overrides.
/// Runs before the generated entry-point loader is added,
/// so the loader's own `LoadScript` lines never warn.
/// Non-UTF-8 scripts ship unscanned (Lua here is strict
/// UTF-8; a lossy scan could rewrite bytes it misread).
pub(super) fn scan_shipped_scripts<S: std::hash::BuildHasher>(
    mods: &[&ModData],
    out_id: &str,
    choices: &HashMap<ConflictKey, Choice, S>,
    r: &mut Run,
    copies: &mut [LooseCopy],
) {
    // Distinct source ids, selection order; the merged id
    // itself needs no warning (its folder is the output).
    let mut olds: Vec<(usize, &str)> = Vec::new();
    for (mi, m) in mods.iter().enumerate() {
        if !m.id.trim().is_empty()
            && !m.id.eq_ignore_ascii_case(out_id)
            && !olds.iter().any(|(_, id)| id.eq_ignore_ascii_case(&m.id))
        {
            olds.push((mi, m.id.as_str()));
        }
    }
    if olds.is_empty() {
        return;
    }
    for copy in copies.iter_mut() {
        if copy.pack_into.is_some() {
            continue;
        }
        let dest = crate::util::slash_path(&copy.dest);
        let dest_lower = dest.to_ascii_lowercase();
        if !dest_lower.starts_with("data/") || !crate::util::ends_with_ignore_case(&dest, ".lua") {
            continue;
        }
        let bytes = match &copy.kind {
            LooseCopyKind::Generated(content) => Some(content.clone()),
            LooseCopyKind::Memory(data) => Some(data.to_vec()),
            LooseCopyKind::File(src) => std::fs::read(src).ok(),
            LooseCopyKind::PakEntry(pak, name) => crate::pak::read_entry(pak, name).ok().flatten(),
        };
        let Some(bytes) = bytes else { continue };
        let Ok(mut text) = String::from_utf8(bytes) else {
            continue;
        };
        let script = dest["Data/".len()..].to_owned();
        // Cheap prefilter: most scripts mention no source
        // id at all, and the scan lexes per old id.
        let text_lower = text.to_ascii_lowercase();
        let mut rewritten = false;
        for (mi, old) in &olds {
            if !text_lower.contains(&old.to_ascii_lowercase()) {
                continue;
            }
            let scan = scan_lua_mod_refs(&text, old);
            if scan.total() == 0 {
                continue;
            }
            let key = ConflictKey::LuaPathOverride(format!(
                "{}|{}",
                dest_lower,
                old.to_ascii_lowercase()
            ));
            let requested = choices.get(&key) == Some(&Choice::ForceLuaPathOverride);
            let message = if requested && scan.exact > 0 {
                let (new_text, count) = rewrite_lua_mod_path(&text, old, out_id);
                text = new_text;
                rewritten = true;
                r.loose_notes.push(format!(
                    "force-overrode {count} hardcoded 'mods/{old}/' path(s) in {script} to 'mods/{out_id}/' at your request (string literals only; other '{old}' mentions unchanged)"
                ));
                format!(
                    "script {script} hardcoded its old mod path 'mods/{old}/…' — force-overridden at your request: {count} replacement(s) in string literals now point at 'mods/{out_id}/'{}",
                    extra_refs_note(scan, old)
                )
            } else if requested {
                format!(
                    "{}; a force override was requested but there is no exact 'mods/{old}/' path to rewrite",
                    warning_message(&script, old, scan)
                )
            } else {
                warning_message(&script, old, scan)
            };
            r.warnings.push(message.clone());
            r.lua_path_warnings.push(LuaPathWarning {
                key,
                mod_index: *mi,
                old_id: (*old).to_owned(),
                script: script.clone(),
                exact_paths: scan.exact,
                other_mentions: scan.mentions,
                possible_fragments: scan.fragments,
                message,
            });
        }
        if rewritten {
            copy.kind = LooseCopyKind::Generated(text.into_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_merge::{build, plan, MergeMeta};
    use crate::model::ModData;
    use std::collections::HashMap;

    #[test]
    fn detection_exact_mention_fragment_comment() {
        // Exact paths: both quote styles, separators and
        // casing; comments and code never count.
        let src = "local a = \"mods/armdayperk/modsettings.cfg\"\n\
                   local b = 'Mods\\\\armdayperk\\\\x.cfg'\n\
                   local c = [[mods/armdayperk/y.cfg]]\n\
                   -- mods/armdayperk/comment.cfg and \"armdayperk\"\n\
                   --[[ mods/armdayperk/block.cfg ]]\n\
                   armdayperk = {}\n";
        assert_eq!(
            scan_lua_mod_refs(src, "armdayperk"),
            LuaRefScan {
                exact: 3,
                mentions: 0,
                fragments: 0
            }
        );
        // Mentions: bounded id in a literal, warn-only.
        // Longer names and the shipped entry filename are
        // not references to the old folder.
        let src = "local tag = \"armdayperk\"\n\
                   System.LogAlways(\"armdayperk loaded\")\n\
                   Script.LoadScript(\"Scripts/Mods/armdayperk.lua\")\n\
                   Script.LoadScript(\"Scripts/Mods/armdayperk_weapons.lua\")\n\
                   local t = \"perk__armdayperk.xml\"\n\
                   local u = \"myarmdayperk\"\n";
        assert_eq!(
            scan_lua_mod_refs(src, "armdayperk"),
            LuaRefScan {
                exact: 0,
                mentions: 2,
                fragments: 0
            }
        );
        // Fragments: concat hides the reference, including
        // an id split across literals and a comment
        // between the pieces. Concatenating into a longer
        // name is not a reference.
        let src = "local a = \"mods/\" .. \"armdayperk\"\n\
                   local b = \"mods/arm\" .. \"dayperk/\" .. file\n\
                   local c = \"mods/\" -- the old folder\n .. \"armdayperk/x.cfg\"\n\
                   local d = \"armdayperk\" .. \"2\"\n";
        assert_eq!(
            scan_lua_mod_refs(src, "armdayperk"),
            LuaRefScan {
                exact: 0,
                mentions: 0,
                fragments: 3
            }
        );
        // A 1–2 char id: mentions are noise, exact paths
        // still warn.
        assert_eq!(
            scan_lua_mod_refs("local a = \"elp loaded\"", "el"),
            LuaRefScan::default()
        );
        assert_eq!(scan_lua_mod_refs("local a = \"mods/el/x\"", "el").exact, 1);
    }

    #[test]
    fn override_rewrites_exact_literals_only_with_count() {
        let src = "local a = \"mods/armdayperk/modsettings.cfg\"\n\
                   local b = 'Mods\\\\armdayperk\\\\x.cfg'\n\
                   local c = [[mods\\armdayperk\\y.cfg]]\n\
                   local tag = \"armdayperk\"\n\
                   local frag = \"mods/\" .. \"armdayperk\"\n\
                   -- mods/armdayperk/comment.cfg\n";
        let (out, count) = rewrite_lua_mod_path(src, "armdayperk", "merged_perks");
        assert_eq!(count, 3);
        assert!(
            out.contains("\"mods/merged_perks/modsettings.cfg\""),
            "{out}"
        );
        // Separator style and `mods` casing preserved.
        assert!(out.contains("'Mods\\\\merged_perks\\\\x.cfg'"), "{out}");
        assert!(out.contains("[[mods\\merged_perks\\y.cfg]]"), "{out}");
        // Mentions, fragments and comments untouched.
        assert!(out.contains("local tag = \"armdayperk\""), "{out}");
        assert!(out.contains("\"mods/\" .. \"armdayperk\""), "{out}");
        assert!(out.contains("-- mods/armdayperk/comment.cfg"), "{out}");
        // No exact path: byte-identical, zero replacements.
        let (same, zero) = rewrite_lua_mod_path("local t = \"armdayperk\"", "armdayperk", "m");
        assert_eq!((same.as_str(), zero), ("local t = \"armdayperk\"", 0));
    }

    #[test]
    fn merge_warns_and_override_is_opt_in_per_warning() {
        let dir = crate::util::temp_dir("merge-lua-path-override");
        let game = dir.to_string_lossy().into_owned();
        let entry = "local p = \"mods/armdayperk/modsettings.cfg\"\n\
                     local q = 'mods/armdayperk/other.cfg'\n\
                     local tag = \"armdayperk\"\n\
                     local frag = \"mods/\" .. \"armdayperk\"\n\
                     -- mods/armdayperk/comment.cfg\n";
        let helper = "local h = \"mods/armdayperk/helper.cfg\"\n";
        for (id, files) in [
            (
                "armdayperk",
                vec![
                    ("Scripts/Mods/armdayperk.lua", entry),
                    ("Scripts/helper.lua", helper),
                ],
            ),
            ("elp", vec![("Scripts/Mods/elp.lua", "-- elp\n")]),
        ] {
            for (inner, body) in files {
                let path = dir.join(format!("Mods/{id}/Data/{inner}"));
                std::fs::create_dir_all(path.parent().expect("script parent")).unwrap();
                std::fs::write(path, body).unwrap();
            }
        }
        let a = ModData::new("armdayperk", "armdayperk", "", "me", "1.0", "2026");
        let b = ModData::new("elp", "elp", "", "me", "1.0", "2026");
        let mods = [&a, &b];
        let p = plan(&mods, &game);
        assert_eq!(p.lua_path_warnings.len(), 2, "{:?}", p.warnings);
        let entry_warning = p
            .lua_path_warnings
            .iter()
            .find(|w| w.script == "Scripts/Mods/armdayperk.lua")
            .expect("entry warning");
        assert_eq!(
            (
                entry_warning.exact_paths,
                entry_warning.other_mentions,
                entry_warning.possible_fragments
            ),
            (2, 1, 1)
        );
        assert!(entry_warning.overridable());
        assert!(
            p.warnings
                .iter()
                .any(|w| w.contains("hardcodes its old mod path")),
            "{:?}",
            p.warnings
        );
        let meta = MergeMeta {
            id: "merged_perks".into(),
            name: "Merged".into(),
            description: String::new(),
            author: "me".into(),
            version: "1.0".into(),
            created: "2026".into(),
        };
        let shipped = |out: &crate::mod_merge::MergeOutput, name: &str| {
            let copy = out
                .copies
                .iter()
                .find(|c| c.dest.ends_with(name))
                .expect("shipped script");
            String::from_utf8(copy.held_bytes().expect("held bytes").to_vec()).expect("utf8 script")
        };
        // No opt-in: byte-identical, warning says unchanged.
        let out = build(&mods, &game, &HashMap::new(), &meta).unwrap();
        assert_eq!(shipped(&out, "Scripts/Mods/armdayperk.lua"), entry);
        assert_eq!(shipped(&out, "Scripts/helper.lua"), helper);
        assert!(
            out.provenance.contains("shipped unchanged"),
            "{}",
            out.provenance
        );
        // Opt in on the entry warning only: its exact paths
        // rewrite (count in provenance), the helper script
        // and the mention/fragment/comment do not.
        let mut choices = HashMap::new();
        choices.insert(entry_warning.key.clone(), Choice::ForceLuaPathOverride);
        let out = build(&mods, &game, &choices, &meta).unwrap();
        let text = shipped(&out, "Scripts/Mods/armdayperk.lua");
        assert_eq!(text.matches("mods/merged_perks/").count(), 2, "{text}");
        assert!(text.contains("local tag = \"armdayperk\""), "{text}");
        assert!(text.contains("\"mods/\" .. \"armdayperk\""), "{text}");
        assert!(text.contains("-- mods/armdayperk/comment.cfg"), "{text}");
        assert_eq!(shipped(&out, "Scripts/helper.lua"), helper);
        assert!(
            out.provenance.contains("force-overrode 2 hardcoded"),
            "{}",
            out.provenance
        );
        assert!(
            out.provenance.contains("2 replacement(s)"),
            "{}",
            out.provenance
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
