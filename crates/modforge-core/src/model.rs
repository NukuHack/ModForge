//! Generic item model: every game table row is a [`ModItem`] whose kind is
//! an [`ItemEntry`] from the registry table, with typed attributes.

pub use crate::data_tables::{BuffOp, ItemEntry};
use crate::data_tables::{BUFF_PARAMS, ENTRIES, VALUE_ENUMS};
use crate::language::Language;
use crate::util::{format_double, format_double_java, parse_double, stem_of};
use crate::xml::XmlNode;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Lazily built static lookup map; the static lives at the call site,
/// so each map is distinct even for equal value types.
macro_rules! lazy_map {
    ($value:ty, $build:expr_2021) => {{
        use std::sync::OnceLock;
        static MAP: OnceLock<crate::util::FastMap<&'static str, $value>> = OnceLock::new();
        MAP.get_or_init(|| $build)
    }};
}

impl ItemEntry {
    #[must_use]
    pub fn all() -> &'static [ItemEntry] {
        ENTRIES
    }
    #[must_use]
    pub fn by_class(class: &str) -> Option<&'static ItemEntry> {
        lazy_map!(&'static ItemEntry, {
            let mut map = crate::util::FastMap::default();
            for e in ENTRIES {
                map.entry(e.class).or_insert(e);
            }
            map
        })
        .get(class)
        .copied()
    }
    #[must_use]
    pub fn by_xml_obj_name(name: &str) -> Option<&'static ItemEntry> {
        lazy_map!(&'static ItemEntry, {
            let mut map = crate::util::FastMap::default();
            for e in ENTRIES {
                map.entry(e.xml_obj_name).or_insert(e);
            }
            map
        })
        .get(name)
        .copied()
    }
    #[must_use]
    pub fn display_name(&self) -> String {
        display_name(self.class)
    }
    #[must_use]
    pub const fn version(&self) -> &'static str {
        self.table_version
    }
    /// Id attribute names: one, or several for composite-key join
    /// tables (`id_key` is `"a+b"` there).
    pub fn id_keys(&self) -> impl Iterator<Item = &'static str> + use<> {
        self.id_key.split('+')
    }
    /// This row's identity: the id attribute value, or composite
    /// values joined with `+` for join tables.
    #[must_use]
    pub fn id_of(&self, element: &XmlNode) -> String {
        self.id_keys()
            .map(|k| element.attr(k).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("+")
    }
    /// File-handler types keep their whole document (storm, weapon classes).
    #[must_use]
    pub fn is_file_handler(&self) -> bool {
        self.xml_obj_name == self.parent_name
    }
    /// The STORM document kind (was `entry.class == "Storm"` magic
    /// string comparisons at every use site).
    #[must_use]
    pub fn is_storm(&self) -> bool {
        self.class == "Storm"
    }
}

#[must_use]
pub fn display_name(class: &str) -> String {
    let mut out = String::with_capacity(class.len() + 4);
    let mut prev: Option<char> = None;
    let mut chars = class.chars().peekable();
    while let Some(cur) = chars.next() {
        if let Some(prev) = prev {
            let next_lower = chars.peek().is_some_and(|c| c.is_lowercase());
            if (prev.is_lowercase() && cur.is_uppercase())
                || (prev.is_uppercase() && cur.is_uppercase() && next_lower)
            {
                out.push(' ');
            }
        }
        out.push(cur);
        prev = Some(cur);
    }
    out
}

#[must_use]
pub fn enum_values(enum_name: &str) -> Option<&'static [crate::data_tables::EnumValue]> {
    lazy_map!(
        &'static [crate::data_tables::EnumValue],
        VALUE_ENUMS.iter().map(|e| (e.name, e.values)).collect()
    )
    .get(enum_name)
    .copied()
}
#[must_use]
pub fn enum_constant(enum_name: &str, value: i64) -> Option<&'static str> {
    enum_values(enum_name)?
        .iter()
        .find(|v| v.value == value)
        .map(|v| v.name)
}

/// Attribute names whose values are localization keys.
pub const LANG_ATTR_HINTS: &[&str] = &[
    "UIName",
    "UIDesc",
    "Desc",
    "UIInfo",
    "perk_ui_lore_desc",
    "perk_ui_desc",
    "perk_ui_name",
    "slot_buff_ui_name",
    "buff_ui_name",
    "buff_ui_desc",
];

/// One `buff_params` segment: either `key<op>value`, or a bare flag /
/// unparseable segment preserved verbatim. (No `'\0'` sentinel op with a
/// meaningless value.)
#[derive(Debug, Clone, PartialEq)]
pub enum BuffParam {
    Op { key: String, op: BuffOp, value: f64 },
    Flag(String),
}

impl BuffParam {
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            BuffParam::Op { key, .. } => key,
            BuffParam::Flag(text) => text,
        }
    }
    pub const fn key_mut(&mut self) -> &mut String {
        match self {
            BuffParam::Op { key, .. } => key,
            BuffParam::Flag(text) => text,
        }
    }
    #[must_use]
    pub fn display_name(&self) -> Option<&'static str> {
        lazy_map!(
            &'static str,
            BUFF_PARAMS
                .iter()
                .map(|p| (p.key, p.display_name))
                .collect()
        )
        .get(self.key())
        .copied()
    }
    #[must_use]
    pub fn serialize(&self) -> String {
        match self {
            BuffParam::Flag(text) => text.clone(),
            BuffParam::Op { key, op, value } => {
                format!("{key}{}{}", op.as_char(), format_double_java(*value))
            }
        }
    }
    /// Parse a comma-separated `buff_params` value. A segment is
    /// typed only when the whole segment is `key<op>number` and the
    /// number survives f64 exactly enough (finite, no underflow to
    /// zero); anything else (junk around a match, `5e999`,
    /// `1e-400`) is preserved verbatim as a flag instead of being
    /// silently rewritten on re-save.
    #[must_use]
    pub fn parse_list(value: &str) -> Vec<BuffParam> {
        value
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| Self::parse_one(t).unwrap_or_else(|| BuffParam::Flag(t.to_owned())))
            .collect()
    }
    fn parse_one(part: &str) -> Option<BuffParam> {
        let chars: Vec<char> = part.chars().collect();
        // whole segment: (\w+)([+\-=*%<>!])([-+]?\d+(?:\.\d+)?)
        for start in 0..1 {
            if !(chars[start].is_alphanumeric() || chars[start] == '_') {
                continue;
            }
            let mut i = start;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let mut oi = i;
            while oi < chars.len() && chars[oi] == ' ' {
                oi += 1;
            }
            if oi >= chars.len() || !"+-=*%<>!".contains(chars[oi]) {
                continue;
            }
            let op = chars[oi];
            let mut num_start = oi + 1;
            while num_start < chars.len() && chars[num_start] == ' ' {
                num_start += 1;
            }
            let mut j = num_start;
            if j < chars.len() && (chars[j] == '-' || chars[j] == '+') {
                j += 1;
            }
            let digits_start = j;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j < chars.len() && chars[j] == '.' {
                let mut k = j + 1;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                if k > j + 1 {
                    j = k;
                }
            }
            if j == digits_start {
                continue;
            }
            // exponent, e.g. 5e2 / 1.5e-3
            if j < chars.len() && (chars[j] == 'e' || chars[j] == 'E') {
                let mut k = j + 1;
                if k < chars.len() && (chars[k] == '-' || chars[k] == '+') {
                    k += 1;
                }
                let exp_start = k;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                if k > exp_start {
                    j = k;
                }
            }
            if chars[j..].iter().any(|c| *c != ' ') {
                continue;
            }
            let key: String = chars[start..i].iter().collect();
            let num: String = chars[num_start..j].iter().collect();
            if let Ok(value) = num.parse::<f64>()
                && value.is_finite()
                && (value != 0.0 || num.chars().all(|c| !c.is_ascii_digit() || c == '0'))
            {
                return Some(BuffParam::Op {
                    key,
                    op: BuffOp::from_char(op)?,
                    value,
                });
            }
        }
        None
    }
}

/// Separator the game writes a list value with (was a bare `char`
/// that could be anything; only these two occur).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListSeparator {
    Space,
    Comma,
}

impl ListSeparator {
    #[must_use]
    pub const fn as_char(self) -> char {
        match self {
            ListSeparator::Space => ' ',
            ListSeparator::Comma => ',',
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttrValue {
    Bool(bool),
    Double(f64),
    /// Serializes the declared value (Java serialized the ordinal — a bug
    /// that corrupted sparse enums on round-trip; fixed here).
    Enum {
        type_name: &'static str,
        constant: &'static str,
        value: i64,
    },
    /// List values plus the separator the game writes them with
    /// (space for name/digit lists, comma where the data uses it).
    List(Vec<String>, ListSeparator),
    BuffParams(Vec<BuffParam>),
    Str(String),
    Uuid(String),
    XmlNode(XmlNode),
}

impl AttrValue {
    #[must_use]
    pub fn serialize(&self) -> String {
        match self {
            AttrValue::Bool(b) => b.to_string(),
            AttrValue::Double(d) => format_double(*d),
            AttrValue::Enum { value, .. } => value.to_string(),
            AttrValue::List(items, sep) => {
                let mut out = String::new();
                for item in items.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    if !out.is_empty() {
                        out.push(sep.as_char());
                    }
                    out.push_str(item);
                }
                out
            }
            AttrValue::BuffParams(params) => {
                let mut out = String::new();
                for param in params {
                    if !out.is_empty() {
                        out.push(',');
                    }
                    out.push_str(&param.serialize());
                }
                out
            }
            AttrValue::Str(s) | AttrValue::Uuid(s) => s.clone(),
            AttrValue::XmlNode(n) => n.render(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    /// Interned: attribute names come from a small closed-ish set, so
    /// every row shares one allocation per distinct name instead of
    /// owning a heap `String` per attribute per item.
    pub name: &'static str,
    pub value: AttrValue,
}

/// The string pool: intern a read-only string, Java-style. Each distinct
/// value is leaked once and thereafter shared as a `&'static str` —
/// callers only ever read it or copy out of it, never mutate in place,
/// so sharing is safe. Used for attribute names and item paths, whose
/// distinct values are bounded by the game's tables/files. (Anything
/// user-typed per keystroke must not be interned on every change.)
#[must_use]
pub fn intern(text: &str) -> &'static str {
    // Thread-local first: parallel table loading interns the same
    // attribute names millions of times; even a shared RwLock read
    // per attribute serializes cores.
    thread_local! {
        static CACHE: std::cell::RefCell<crate::util::FastIndexSet<&'static str>> =
            std::cell::RefCell::new(crate::util::FastIndexSet::default());
    }
    if let Some(s) = CACHE.with(|c| c.borrow().get(text).copied()) {
        return s;
    }
    let interned = intern_global(text);
    CACHE.with(|c| {
        c.borrow_mut().insert(interned);
    });
    interned
}

fn intern_global(text: &str) -> &'static str {
    use std::sync::{OnceLock, RwLock};
    static POOL: OnceLock<RwLock<crate::util::FastIndexSet<&'static str>>> = OnceLock::new();
    let pool = POOL.get_or_init(|| RwLock::new(crate::util::FastIndexSet::default()));
    // read-mostly: after warmup nearly every intern is a shared read,
    // so parallel table loading doesn't serialize on this lock
    if let Some(s) = pool
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(text)
    {
        return s;
    }
    let mut pool = pool
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = pool.get(text) {
        return s;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    pool.insert(leaked);
    leaked
}

/// Seeded attribute-name -> enum type, from `Attributes.java`.
fn seeded_enum(name: &str) -> Option<&'static str> {
    // Attribute name == enum name for these; specials below rename.
    const IDENTITY: &[&str] = &[
        "ArmorArchetype",
        "AmmoClass",
        "ArmorSurface",
        "BodyLayerType",
        "CraftingMaterialSubtype",
        "CraftingMaterialType",
        "DiceBadgeSubtype",
        "DiceBadgeType",
        "DocumentClass",
        "FoodSubtype",
        "FoodType",
        "ItemCategory",
        "ItemTag",
        "ItemUiSound",
        "KeySubtype",
        "KeyType",
        "MiscSubtype",
        "MiscType",
        "NpcToolSubtype",
        "OintmentItemSubtype",
        "OintmentItemType",
    ];
    if let Some(found) = IDENTITY.iter().find(|n| **n == name) {
        return Some(found);
    }
    Some(match name {
        "buff_ai_tag_id" => "BuffAiTag",
        "buff_class_id" => "BuffClass",
        "buff_exclusivity_id" => "BuffExclusivity",
        "buff_family_id" => "BuffFamily",
        "buff_lifetime_id" => "BuffLifetime",
        "buff_ui_type_id" => "BuffUiType",
        "buff_ui_visibility_id" => "BuffUiVisibility",
        "stat_selector" => "StatSelector",
        "exclude_in_game_mode" => "ExcludeInGameMode",
        "skill_selector" => "SkillSelector",
        "visibility" => "Visibility",
        "Class" => "WeaponClass",
        "SubClass" => "WeaponSubClass",
        _ => return None,
    })
}

impl Attribute {
    #[must_use]
    pub fn new(name: &str, value: AttrValue) -> Self {
        Attribute {
            name: intern(name),
            value,
        }
    }
    pub fn string(name: &str, value: impl Into<String>) -> Self {
        Self::new(name, AttrValue::Str(value.into()))
    }

    /// Typed attribute from a raw XML name/value pair. Inference is
    /// deterministic per value (Java's global first-seen type map made the
    /// result load-order dependent).
    pub fn create(name: &str, raw: &str) -> Attribute {
        let value = raw.trim();
        if value.is_empty() {
            return Self::string(name, "");
        }
        if name == "buff_params" {
            let list = BuffParam::parse_list(value);
            if !list.is_empty() {
                return Self::new(name, AttrValue::BuffParams(list));
            }
            return Self::string(name, value);
        }
        if let Some(enum_name) = seeded_enum(name) {
            if let Ok(i) = value.parse::<i64>() {
                if let Some(constant) = enum_constant(enum_name, i) {
                    return Self::new(
                        name,
                        AttrValue::Enum {
                            type_name: enum_name,
                            constant,
                            value: i,
                        },
                    );
                }
                if i.unsigned_abs() <= 9_007_199_254_740_992 {
                    return Self::new(name, AttrValue::Double(i as f64));
                }
                return Self::string(name, value);
            }
            // Non-integer enum value: keep verbatim rather than rewriting.
            return Self::string(name, value);
        }
        // Byte-wise suffix check: slicing &name[len-5..] panics when a
        // multi-byte char straddles that boundary (fuzz-found).
        if name.len() >= 5 && name.as_bytes()[name.len() - 5..].eq_ignore_ascii_case(b"class") {
            return Self::string(name, value);
        }
        if value == "true" || value == "false" {
            return Self::new(name, AttrValue::Bool(value == "true"));
        }
        if value.contains(' ')
            && value
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_whitespace())
        {
            return Self::new(
                name,
                AttrValue::List(
                    value.split_whitespace().map(str::to_owned).collect(),
                    ListSeparator::Space,
                ),
            );
        }
        // Space-separated identifier lists (EquipmentSlotNames,
        // MeleeClassNames, …): a list of names, not one long string.
        if (name.ends_with("Names") || name.ends_with("List"))
            && value.contains(' ')
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '*' | ' '))
        {
            return Self::new(
                name,
                AttrValue::List(
                    value.split_whitespace().map(str::to_owned).collect(),
                    ListSeparator::Space,
                ),
            );
        }
        // Java UUID.fromString also accepts shortened forms; only treat
        // canonical 36-char values as UUIDs so ids stay verbatim. Shape
        // check first: parse_str on every string attribute is wasted work.
        if value.len() == 36
            && value.as_bytes().get(8) == Some(&b'-')
            && uuid::Uuid::parse_str(value).is_ok()
        {
            return Self::new(name, AttrValue::Uuid(value.to_owned()));
        }
        if let Some(d) = parse_double(value) {
            // Only plain decimal notation becomes a number; "NaN"/"1d" etc.
            // stay strings so they round-trip verbatim.
            let plain = value
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
            // Keep verbatim when numeric form would lose information:
            // non-finite, leading +/zeros, or format doesn't parse back.
            let weird = value.starts_with('+')
                || (value.len() > 1
                    && value.starts_with('0')
                    && value.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
                // Underflow to zero (1e-400) and negative zero
                // would serialize as plain 0: keep verbatim.
                || (d == 0.0 && value.bytes().any(|b| b.is_ascii_digit() && b != b'0'))
                || (d == 0.0 && d.is_sign_negative());
            if plain
                && !weird
                && d.is_finite()
                && format_double(d).parse::<f64>().is_ok_and(|back| back == d)
            {
                return Self::new(name, AttrValue::Double(d));
            }
        }
        Self::string(name, value)
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        self.value.serialize()
    }

    /// What a human should see: like `serialize`, except a parsed child
    /// element (preset refs, `PresetItem`, …) shows its summary instead
    /// of raw XML.
    #[must_use]
    pub fn display_value(&self) -> String {
        match &self.value {
            AttrValue::XmlNode(node) => {
                let summary = node.summary();
                // "Text: Text (StringName=…)" / "ShopItemFilter[0]:
                // ShopItemFilter (filter=…)" — the attribute name
                // already says the tag, don't repeat it.
                let base = self.name.split('[').next().unwrap_or(self.name);
                if base == node.tag
                    && let Some(rest) = summary
                        .strip_prefix(&node.tag)
                        .map(str::trim_start)
                        .filter(|r| !r.is_empty())
                {
                    return rest.to_owned();
                }
                summary
            }
            _ => self.value.serialize(),
        }
    }
}

/// What an item *is*: a table row with attributes, or a STORM document.
/// A storm item has no attributes and a table row has no storm — the
/// enum makes the invalid combinations unrepresentable.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemBody {
    Attributes(Vec<Attribute>),
    Storm(crate::storm::Storm),
}

/// Where an item/icon lives: an optional `.pak` name plus the path
/// inside it, kept as separate fields. The legacy representation was a
/// single `"pak:inner/path"` string re-split on `':'` at every use —
/// which breaks on Windows paths (`C:\\...` splits at the drive colon)
/// and let each consumer re-derive the parts with slightly different
/// rules. Both halves are interned in the string pool, so the thousands
/// of rows from one file share two pointers and clone is free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemPath {
    pak: Option<&'static str>,
    inner: &'static str,
}

impl ItemPath {
    #[must_use]
    pub fn new(pak: Option<&str>, inner: &str) -> ItemPath {
        ItemPath {
            pak: pak.filter(|p| !p.is_empty()).map(intern),
            inner: intern(inner),
        }
    }
    /// Parse the legacy `"pak:inner"` form. A prefix only counts as a
    /// pak when it cannot be part of a filesystem path: non-empty, no
    /// path separators, and not a single-character Windows drive.
    #[must_use]
    pub fn parse(text: &str) -> ItemPath {
        if let Some(i) = text.find(':') {
            let (prefix, inner) = (&text[..i], &text[i + 1..]);
            if prefix.len() > 1 && !prefix.contains(['/', '\\']) && !inner.is_empty() {
                return ItemPath::new(Some(prefix), inner);
            }
        }
        ItemPath::new(None, text)
    }
    #[must_use]
    pub const fn pak(&self) -> Option<&'static str> {
        self.pak
    }
    #[must_use]
    pub const fn inner(&self) -> &'static str {
        self.inner
    }
    /// Pak name without extension, for the staging folder.
    #[must_use]
    pub fn pak_stem(&self) -> Option<&str> {
        let pak = self.pak()?;
        Some(pak.rfind('.').filter(|&d| d > 0).map_or(pak, |d| &pak[..d]))
    }
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.inner.rsplit('/').next().unwrap_or(self.inner)
    }
    pub fn set_pak(&mut self, pak: Option<&str>) {
        self.pak = pak.filter(|p| !p.trim().is_empty()).map(intern);
    }
    #[must_use]
    pub fn with_inner(&self, inner: &str) -> ItemPath {
        ItemPath {
            pak: self.pak,
            inner: intern(inner),
        }
    }
}

impl std::fmt::Display for ItemPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.pak {
            Some(pak) => write!(f, "{pak}:{}", self.inner),
            None => write!(f, "{}", self.inner),
        }
    }
}

macro_rules! item_path_from {
    ($($ty:ty),*) => {$(
        impl From<$ty> for ItemPath {
            fn from(text: $ty) -> ItemPath {
                ItemPath::parse(&text)
            }
        }
    )*};
}
item_path_from!(&str, String, &String);

#[derive(Debug, Clone)]
pub struct ModItem {
    /// Pointer into the static registry (or a leaked generic entry).
    pub entry: &'static ItemEntry,
    pub id: String,
    pub path: ItemPath,
    pub body: ItemBody,
}

impl PartialEq for ModItem {
    /// Java equality: concrete class + id + path, attributes ignored.
    fn eq(&self, other: &Self) -> bool {
        self.entry.class == other.entry.class && self.id == other.id && self.path == other.path
    }
}

impl ModItem {
    /// Deep equality incl. attributes/body. `PartialEq` is
    /// identity only (class+id+path, Java semantics) — dirty
    /// checks and undo must use this, or attribute edits look
    /// like no change at all.
    #[must_use]
    pub fn same_content(&self, other: &Self) -> bool {
        self == other && self.body == other.body
    }
    pub fn new(
        entry: &'static ItemEntry,
        id: impl Into<String>,
        path: impl Into<ItemPath>,
    ) -> Self {
        ModItem {
            entry,
            id: id.into(),
            path: path.into(),
            body: ItemBody::Attributes(Vec::new()),
        }
    }
    pub fn with_attributes(
        entry: &'static ItemEntry,
        id: impl Into<String>,
        path: impl Into<ItemPath>,
        attributes: Vec<Attribute>,
    ) -> Self {
        ModItem {
            entry,
            id: id.into(),
            path: path.into(),
            body: ItemBody::Attributes(attributes),
        }
    }
    pub fn new_storm(
        entry: &'static ItemEntry,
        id: impl Into<String>,
        path: impl Into<ItemPath>,
        storm: crate::storm::Storm,
    ) -> Self {
        ModItem {
            entry,
            id: id.into(),
            path: path.into(),
            body: ItemBody::Storm(storm),
        }
    }
    /// Attributes of a table row; empty for storm items.
    #[must_use]
    pub fn attributes(&self) -> &[Attribute] {
        match &self.body {
            ItemBody::Attributes(attrs) => attrs,
            ItemBody::Storm(_) => &[],
        }
    }
    pub const fn attributes_mut(&mut self) -> Option<&mut Vec<Attribute>> {
        match &mut self.body {
            ItemBody::Attributes(attrs) => Some(attrs),
            ItemBody::Storm(_) => None,
        }
    }
    #[must_use]
    pub const fn storm(&self) -> Option<&crate::storm::Storm> {
        match &self.body {
            ItemBody::Storm(storm) => Some(storm),
            ItemBody::Attributes(_) => None,
        }
    }
    pub const fn storm_mut(&mut self) -> Option<&mut crate::storm::Storm> {
        match &mut self.body {
            ItemBody::Storm(storm) => Some(storm),
            ItemBody::Attributes(_) => None,
        }
    }
    #[must_use]
    pub const fn is_storm(&self) -> bool {
        matches!(self.body, ItemBody::Storm(_))
    }
    #[must_use]
    /// Pak part of the path, `None` for loose files (was an
    /// empty-string sentinel).
    pub const fn path_prefix(&self) -> Option<&str> {
        self.path.pak()
    }
    #[must_use]
    pub const fn path_without_prefix(&self) -> &str {
        self.path.inner()
    }
    pub fn set_path_prefix(&mut self, prefix: &str) {
        self.path.set_pak(Some(prefix));
    }
    pub fn remove_path_prefix(&mut self) {
        self.path.set_pak(None);
    }
    #[must_use]
    pub fn find_attr_exact(&self, name: &str) -> Option<&Attribute> {
        self.attributes().iter().find(|a| a.name == name)
    }
    #[must_use]
    pub fn attr_string(&self, name: &str) -> Option<String> {
        self.find_attr_exact(name).map(Attribute::serialize)
    }
    /// Human label borrowed from the row: `perk_name`/`buff_name`/`Name`/…
    /// when present as a plain string, else the id. No allocation, for
    /// filtering/rendering thousands of rows per frame.
    #[must_use]
    pub fn display_label_ref(&self) -> &str {
        // One pass over the attributes (filtering scans every row):
        // remember the first occurrence of each label name, in
        // priority order, then pick the first usable one.
        const NAMES: [&str; 5] = ["perk_name", "buff_name", "Name", "name", "item_name"];
        // First occurrence per name wins, usable or not — three
        // states a nested Option used to encode.
        #[derive(Clone, Copy)]
        enum Slot<'a> {
            Unseen,
            Unusable,
            Label(&'a str),
        }
        let mut found = [Slot::Unseen; 5];
        for attr in self.attributes() {
            if let Some(slot) = NAMES.iter().position(|n| *n == attr.name)
                && matches!(found[slot], Slot::Unseen)
            {
                found[slot] = match &attr.value {
                    AttrValue::Str(v) | AttrValue::Uuid(v) if !v.trim().is_empty() => {
                        Slot::Label(v.as_str())
                    }
                    _ => Slot::Unusable,
                };
            }
        }
        found
            .into_iter()
            .find_map(|slot| match slot {
                Slot::Label(label) => Some(label),
                Slot::Unseen | Slot::Unusable => None,
            })
            .unwrap_or(&self.id)
    }
    /// Human label: `perk_name`/`buff_name`/`Name`/… when present, else id.
    #[must_use]
    pub fn display_label(&self) -> String {
        // non-string name attributes (rare) still serialize as before
        for name in ["perk_name", "buff_name", "Name", "name", "item_name"] {
            if let Some(attr) = self.find_attr_exact(name)
                && !matches!(attr.value, AttrValue::Str(_) | AttrValue::Uuid(_))
            {
                let v = attr.serialize();
                if !v.trim().is_empty() {
                    return v;
                }
            }
        }
        self.display_label_ref().to_owned()
    }
    /// Icon reference: perks/buffs use `icon_id`, items use `IconId`.
    #[must_use]
    pub fn icon_id(&self) -> Option<String> {
        self.icon_id_ref().map(str::to_owned).or_else(|| {
            self.attr_string("icon_id")
                .or_else(|| self.attr_string("IconId"))
                .filter(|v| !v.trim().is_empty())
        })
    }

    /// Borrowed [`Self::icon_id`]: list rows check this per frame,
    /// so it must not allocate. Only plain-string values borrow;
    /// a non-string icon attribute (never seen in game data)
    /// reports None here where `attr_string` would serialize it.
    #[must_use]
    pub fn icon_id_ref(&self) -> Option<&str> {
        ["icon_id", "IconId"]
            .iter()
            .find_map(|name| match self.find_attr_exact(name).map(|a| &a.value) {
                Some(AttrValue::Str(v) | AttrValue::Uuid(v)) => Some(v.as_str()),
                _ => None,
            })
            .filter(|v| !v.trim().is_empty())
    }
    /// Any localization reference at all (alloc-free;
    /// `lang_keys` builds the full list).
    #[must_use]
    pub fn has_lang_keys(&self) -> bool {
        fn any_string_name(node: &XmlNode) -> bool {
            node.attr("StringName")
                .is_some_and(|k| !k.trim().is_empty())
                || node.children.iter().any(any_string_name)
        }
        self.attributes().iter().any(|attr| match &attr.value {
            AttrValue::Str(_) => LANG_ATTR_HINTS.contains(&attr.name),
            AttrValue::XmlNode(node) => any_string_name(node),
            _ => false,
        })
    }
    /// (attribute name, localization key) pairs this row references,
    /// including `StringName` child elements (menu/tutorial tables).
    #[must_use]
    pub fn lang_keys(&self) -> Vec<(&'static str, String)> {
        fn collect(node: &XmlNode, attr_name: &'static str, out: &mut Vec<(&'static str, String)>) {
            if let Some(key) = node.attr("StringName")
                && !key.trim().is_empty()
            {
                out.push((attr_name, key.trim().to_owned()));
            }
            for child in &node.children {
                collect(child, attr_name, out);
            }
        }
        let mut out = Vec::new();
        for attr in self.attributes() {
            match &attr.value {
                AttrValue::Str(v) if LANG_ATTR_HINTS.contains(&attr.name) => {
                    out.push((attr.name, v.clone()));
                }
                AttrValue::XmlNode(node) => collect(node, attr.name, &mut out),
                _ => {}
            }
        }
        out
    }
    #[must_use]
    pub fn lang_attributes(&self) -> Vec<&Attribute> {
        self.attributes()
            .iter()
            .filter(|a| LANG_ATTR_HINTS.contains(&a.name) && matches!(a.value, AttrValue::Str(_)))
            .collect()
    }
    /// In-game console command that grants this row to the player,
    /// for quick testing of a modded item/perk/buff (ported from
    /// upstream Destuur/ModForge's "copy command" action). `None`
    /// for table rows that cannot be granted this way, and for an
    /// empty id. Ids are verbatim in this app, so the Lua forms
    /// escape `\` and `'` instead of assuming a well-behaved id.
    #[must_use]
    pub fn console_command(&self) -> Option<String> {
        if self.id.trim().is_empty() {
            return None;
        }
        let lua_id = self.id.replace('\\', "\\\\").replace('\'', "\\'");
        match self.entry.class {
            "Perk" => Some(format!("#player.soul:AddPerk('{lua_id}')")),
            "Buff" => Some(format!("#player.soul:AddBuff('{lua_id}')")),
            // Inventory rows live in item.xml; STORM rows are
            // item-like enough that upstream grants them the same way.
            _ if self.entry.file_name == "item" || self.entry.is_storm() => {
                Some(format!("wh_cheat_addItem {}", self.id))
            }
            _ => None,
        }
    }
    #[must_use]
    pub fn details(&self) -> String {
        let mut out = format!(
            "ID:    {}\nClass: {}\nPath:  {}\n",
            self.id, self.entry.class, self.path
        );
        if !self.attributes().is_empty() {
            out.push_str("\nAttributes:\n");
            for a in self.attributes() {
                let _ = writeln!(out, "  • {}: {}", a.name, a.display_value());
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct Icon {
    pub data: Vec<u8>,
    pub path: ItemPath,
}

#[derive(Debug, Default)]
pub struct ModData {
    pub items: Vec<ModItem>,
    pub config: IndexMap<String, String>,
    pub localizations: BTreeMap<Language, IndexMap<String, String>>,
    /// Private so every mutation invalidates `icon_index`;
    /// read via [`ModData::icons`].
    icons: Vec<Icon>,
    /// Lazily built lookup index over `icons` (see
    /// [`ModData::get_icon`]); shared with clones, dropped
    /// by any icon mutation on this copy.
    icon_index: std::sync::OnceLock<std::sync::Arc<IconIndex>>,
    pub supports_game_versions: Vec<String>,
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub mod_version: String,
    pub created_on: String,
    pub modifies_level: bool,
    /// Load problems worth showing (skipped unreadable pak
    /// entries): an incomplete load must not look clean,
    /// especially before export prunes stale paks.
    pub load_warnings: Vec<String>,
    /// Pak entries that could not be read at load and were
    /// skipped: the model is incomplete, so export refuses
    /// unless the user explicitly confirms (pruning could
    /// delete the previously-good pak holding them).
    pub skipped_pak_entries: usize,
    /// Folder this mod was loaded from, when it came from
    /// disk. The folder is the mod's identity; `id` is
    /// manifest metadata the user can edit. Resolving the
    /// folder by a just-edited id created a fresh empty
    /// folder and exported only represented content there,
    /// orphaning the real Data pak/loose files. `None` for
    /// new/merged mods not yet on disk.
    pub source_folder: Option<std::path::PathBuf>,
    /// Explicit export destination ("Export as"): when set,
    /// save/export write here instead of the installed
    /// folder. Only set on the clone handed to export, never
    /// on the loaded mod itself.
    pub target_folder: Option<std::path::PathBuf>,
}

impl Clone for ModData {
    fn clone(&self) -> Self {
        let icon_index = std::sync::OnceLock::new();
        if let Some(index) = self.icon_index.get() {
            // Same icons, same index: share it instead of
            // rebuilding on the clone's first lookup.
            let _ = icon_index.set(std::sync::Arc::clone(index));
        }
        ModData {
            items: self.items.clone(),
            config: self.config.clone(),
            localizations: self.localizations.clone(),
            icons: self.icons.clone(),
            icon_index,
            supports_game_versions: self.supports_game_versions.clone(),
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            author: self.author.clone(),
            mod_version: self.mod_version.clone(),
            created_on: self.created_on.clone(),
            modifies_level: self.modifies_level,
            load_warnings: self.load_warnings.clone(),
            skipped_pak_entries: self.skipped_pak_entries,
            source_folder: self.source_folder.clone(),
            target_folder: self.target_folder.clone(),
        }
    }
}

/// First-match index over a mod's icons, one map per
/// lookup priority in [`ModData::get_icon`].
#[derive(Debug, Default)]
struct IconIndex {
    exact_path: crate::util::FastMap<String, usize>,
    exact_stem: crate::util::FastMap<String, usize>,
    ci_path: crate::util::FastMap<String, usize>,
    ci_stem: crate::util::FastMap<String, usize>,
}

impl IconIndex {
    fn build(icons: &[Icon]) -> IconIndex {
        let mut index = IconIndex::default();
        for (i, icon) in icons.iter().enumerate() {
            let path = icon.path.inner();
            let stem = stem_of(path);
            index.exact_path.entry(path.to_owned()).or_insert(i);
            index.exact_stem.entry(stem.to_owned()).or_insert(i);
            index.ci_path.entry(path.to_ascii_lowercase()).or_insert(i);
            index.ci_stem.entry(stem.to_ascii_lowercase()).or_insert(i);
        }
        index
    }
    fn lookup(&self, key: &str) -> Option<usize> {
        if let Some(&i) = self.exact_path.get(key) {
            return Some(i);
        }
        if let Some(&i) = self.exact_stem.get(key) {
            return Some(i);
        }
        let lower = crate::util::ascii_lowercase_cow(key);
        self.ci_path
            .get(lower.as_ref())
            .or_else(|| self.ci_stem.get(lower.as_ref()))
            .copied()
    }
}

impl ModData {
    #[must_use]
    pub fn new(
        id: &str,
        name: &str,
        description: &str,
        author: &str,
        version: &str,
        created: &str,
    ) -> Self {
        ModData {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            author: author.into(),
            mod_version: version.into(),
            created_on: created.into(),
            ..Default::default()
        }
    }
    #[must_use]
    pub fn game() -> Self {
        let mut m = ModData::new(
            "kdc2",
            "Kingdom Come Deliverance 2",
            "The game itself : Kingdom Come Deliverance II",
            "Warhorse Studios",
            "1.*",
            "2026",
        );
        m.modifies_level = true;
        m.supports_game_versions = vec!["*".to_owned()];
        m
    }
    /// Display title: the manifest name, or the id when the
    /// name is blank (whitespace-only counts as blank — the
    /// merge page already treated it so, other pages showed
    /// an empty label). The one home for this fallback.
    #[must_use]
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
    /// On-disk folder for save/export: the folder the mod
    /// was loaded from while it still exists (an edited
    /// `id` must not orphan it), else resolved by id.
    #[must_use]
    pub fn folder_in(&self, game_dir: &str) -> std::path::PathBuf {
        if let Some(target) = &self.target_folder {
            return target.clone();
        }
        // Only an installed mod's folder is identity: a mod
        // imported from elsewhere exports into Mods/ as
        // before, not back into the import source.
        let installed = self.source_folder.as_ref().is_some_and(|folder| {
            folder.is_dir()
                && folder.parent().is_some_and(|parent| {
                    let root = crate::paths::mods_dir(game_dir);
                    parent == root
                        || parent
                            .canonicalize()
                            .ok()
                            .zip(root.canonicalize().ok())
                            .is_some_and(|(parent, root)| parent == root)
                })
        });
        match &self.source_folder {
            Some(folder) if installed => folder.clone(),
            _ => crate::paths::mod_folder(game_dir, &self.id),
        }
    }
    #[must_use]
    pub fn data_dir_in(&self, game_dir: &str) -> std::path::PathBuf {
        crate::paths::existing_child_ci(&self.folder_in(game_dir), "Data")
    }
    #[must_use]
    pub fn local_dir_in(&self, game_dir: &str) -> std::path::PathBuf {
        crate::paths::existing_child_ci(&self.folder_in(game_dir), "Localization")
    }
    #[must_use]
    pub fn staging_in(&self, game_dir: &str) -> std::path::PathBuf {
        self.data_dir_in(game_dir).join("_stage")
    }
    pub fn add_item(&mut self, item: ModItem) {
        // Same class+id already present: update it (re-adding an edited
        // item must not duplicate it or silently drop the edits).
        match self
            .items
            .iter_mut()
            .find(|i| i.entry.class == item.entry.class && i.id == item.id)
        {
            Some(slot) => *slot = item,
            None => self.items.push(item),
        }
    }
    /// Batch [`add_item`](Self::add_item): one index build instead of a
    /// linear scan per item (importing/cloning thousands of rows into a
    /// mod was O(n^2)).
    pub fn add_items(&mut self, items: impl IntoIterator<Item = ModItem>) {
        // Hash-keyed index: cloning every existing + incoming id
        // into a (class, id) map was the bulk of the cost. Candidates
        // are verified against the real items, so collisions only
        // cost a comparison.
        fn key(class: &str, id: &str) -> u64 {
            let hash = crate::util::fnv1a(class.as_bytes());
            let hash = crate::util::fnv1a_update(hash, &[0]);
            crate::util::fnv1a_update(hash, id.as_bytes())
        }
        let mut index: IndexMap<u64, Vec<usize>> = IndexMap::with_capacity(self.items.len());
        for (i, item) in self.items.iter().enumerate() {
            index
                .entry(key(item.entry.class, &item.id))
                .or_default()
                .push(i);
        }
        for item in items {
            let k = key(item.entry.class, &item.id);
            let slot = index.get(&k).and_then(|candidates| {
                candidates.iter().copied().find(|&i| {
                    self.items[i].entry.class == item.entry.class && self.items[i].id == item.id
                })
            });
            if let Some(slot) = slot {
                self.items[slot] = item;
            } else {
                index.entry(k).or_default().push(self.items.len());
                self.items.push(item);
            }
        }
    }
    pub fn add_local(&mut self, lang: Language, entries: IndexMap<String, String>) {
        // Java lost the first add for a language; fixed.
        self.localizations.entry(lang).or_default().extend(entries);
    }
    #[must_use]
    pub fn icons(&self) -> &[Icon] {
        &self.icons
    }
    pub fn set_icons(&mut self, icons: Vec<Icon>) {
        self.icons = icons;
        self.icon_index.take();
    }
    pub fn push_icon(&mut self, icon: Icon) {
        self.icons.push(icon);
        self.icon_index.take();
    }
    pub fn clear_icons(&mut self) {
        self.icons.clear();
        self.icon_index.take();
    }
    pub fn retain_icons(&mut self, keep: impl FnMut(&Icon) -> bool) {
        self.icons.retain(keep);
        self.icon_index.take();
    }
    /// Icon by path/stem key. Priority: exact path, exact
    /// stem, case-insensitive path, case-insensitive stem
    /// (first icon wins within each). Above a small count
    /// this goes through a lazily built index: the linear
    /// scan was ~0.4 ms per distinct icon id against a
    /// synthetic 8k-icon set, paid once per id on the
    /// items-list render path (textures are cached after).
    #[must_use]
    pub fn get_icon(&self, key: &str) -> Option<&Icon> {
        const INDEX_THRESHOLD: usize = 32;
        if self.icons.len() > INDEX_THRESHOLD {
            let index = self
                .icon_index
                .get_or_init(|| std::sync::Arc::new(IconIndex::build(&self.icons)));
            return index.lookup(key).map(|i| &self.icons[i]);
        }
        let mut stem_match = None;
        let mut ci_path_match = None;
        let mut ci_stem_match = None;
        for icon in &self.icons {
            let path = icon.path.inner();
            if path == key {
                return Some(icon);
            }
            let stem = stem_of(path);
            if stem_match.is_none() && stem == key {
                stem_match = Some(icon);
            } else if ci_path_match.is_none() && path.eq_ignore_ascii_case(key) {
                ci_path_match = Some(icon);
            } else if ci_stem_match.is_none() && stem.eq_ignore_ascii_case(key) {
                ci_stem_match = Some(icon);
            }
        }
        stem_match.or(ci_path_match).or(ci_stem_match)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn numeric_attrs_that_would_lose_information_stay_verbatim() {
        for value in ["1e-400", "-0", "-0.0", "5e999", "+3", "007"] {
            let attr = Attribute::create("x", value);
            assert_eq!(attr.serialize(), value, "{value}");
        }
        assert_eq!(Attribute::create("x", "0").serialize(), "0");
        assert_eq!(Attribute::create("x", "1.5").serialize(), "1.5");
        // buff_params segments that would lose information stay verbatim
        let attr = Attribute::create("buff_params", "a+5e999,b+1e-400,c+5junk,!!d+5,e+5,f+0");
        assert_eq!(
            attr.serialize(),
            "a+5e999,b+1e-400,c+5junk,!!d+5,e+5.0,f+0.0"
        );
    }

    use super::*;

    #[test]
    fn item_path_separates_pak_from_inner() {
        let p = ItemPath::parse("Tables.pak:Libs/Tables/rpg/perk.xml");
        assert_eq!(p.pak(), Some("Tables.pak"));
        assert_eq!(p.inner(), "Libs/Tables/rpg/perk.xml");
        assert_eq!(p.pak_stem(), Some("Tables"));
        assert_eq!(p.file_name(), "perk.xml");
        assert_eq!(p.to_string(), "Tables.pak:Libs/Tables/rpg/perk.xml");
        // Windows drive paths must not split at the drive colon
        let win = ItemPath::parse(r"C:\Games\KCD2\Data\Tables.pak");
        assert_eq!(win.pak(), None);
        assert_eq!(win.inner(), r"C:\Games\KCD2\Data\Tables.pak");
        let loose = ItemPath::parse("Libs/Tables/item.xml");
        assert_eq!(loose.pak(), None);
        assert_eq!(loose.to_string(), "Libs/Tables/item.xml");
    }

    #[test]
    fn same_content_sees_attribute_edits_identity_eq_does_not() {
        let perk = ItemEntry::by_class("Perk").unwrap();
        let a = ModItem::with_attributes(
            perk,
            "p",
            "x.pak:a.xml",
            vec![Attribute::create("Name", "one")],
        );
        let mut b = a.clone();
        assert!(a.same_content(&b));
        b.attributes_mut().unwrap()[0] = Attribute::create("Name", "two");
        assert_eq!(a, b, "identity equality ignores attributes");
        assert!(!a.same_content(&b), "dirty/undo compare must not");
    }

    #[test]
    fn attribute_create_and_serialize() {
        assert_eq!(Attribute::create("x", "true").serialize(), "true");
        assert_eq!(Attribute::create("x", "30.0").serialize(), "30");
        assert_eq!(Attribute::create("x", "-500.0").serialize(), "-500");
        assert_eq!(Attribute::create("Name", "sword").serialize(), "sword");
        assert_eq!(Attribute::create("list", "1 2 3").serialize(), "1 2 3");
        let names = Attribute::create("EquipmentSlotNames", "collar head_hood gloves");
        assert!(matches!(
            names.value,
            AttrValue::List(_, ListSeparator::Space)
        ));
        assert_eq!(names.serialize(), "collar head_hood gloves");
        // sparse enum: declared value round-trips, not ordinal
        let a = Attribute::create("ArmorArchetype", "106");
        assert_eq!(a.serialize(), "106");
        let a = Attribute::create("Class", "4");
        assert!(matches!(
            a.value,
            AttrValue::Enum {
                type_name: "WeaponClass",
                value: 4,
                ..
            }
        ));
        assert_eq!(a.serialize(), "4");
        // unknown enum value falls back to number
        assert_eq!(Attribute::create("AmmoClass", "99").serialize(), "99");
        let bp = Attribute::create("buff_params", "strength+25,agility*1.5,LimitSprint");
        assert_eq!(bp.serialize(), "strength+25.0,agility*1.5,LimitSprint");
    }

    #[test]
    fn add_items_batch_replaces_and_appends() {
        let perk = ItemEntry::by_class("Perk").unwrap();
        let mut m = ModData::default();
        m.add_items((0..100).map(|i| ModItem::new(perk, format!("p{i}"), "x.pak:a.xml")));
        assert_eq!(m.items.len(), 100);
        // same class+id replaces in place, new ids append
        m.add_items([
            ModItem::new(perk, "p0", "x.pak:b.xml"),
            ModItem::new(perk, "p100", "x.pak:a.xml"),
        ]);
        assert_eq!(m.items.len(), 101);
        assert_eq!(m.items[0].path.inner(), "b.xml");
    }

    #[test]
    fn get_icon_priority_exact_then_stem_then_case_insensitive() {
        let mut m = ModData::default();
        for path in ["icons/Sword.dds", "other/sword.png", "SWORD"] {
            m.push_icon(Icon {
                data: Vec::new(),
                path: ItemPath::parse(path),
            });
        }
        // exact stem beats case-insensitive matches
        assert_eq!(m.get_icon("sword").unwrap().path.inner(), "other/sword.png");
        // exact path wins outright
        assert_eq!(m.get_icon("SWORD").unwrap().path.inner(), "SWORD");
        // case-insensitive path beats case-insensitive stem
        assert_eq!(m.get_icon("sWoRd").unwrap().path.inner(), "SWORD");
        assert!(m.get_icon("axe").is_none());
    }

    #[test]
    fn get_icon_indexed_path_matches_priority_and_invalidates() {
        // Above the index threshold, same priority rules;
        // mutations and clones must not serve stale icons.
        let mut m = ModData::default();
        for i in 0..64 {
            m.push_icon(Icon {
                data: Vec::new(),
                path: ItemPath::parse(&format!("icons/icon_{i}.dds")),
            });
        }
        m.push_icon(Icon {
            data: Vec::new(),
            path: ItemPath::parse("other/Sword.dds"),
        });
        m.push_icon(Icon {
            data: Vec::new(),
            path: ItemPath::parse("icons/sword.dds"),
        });
        assert_eq!(m.get_icon("sword").unwrap().path.inner(), "icons/sword.dds");
        assert_eq!(m.get_icon("SWORD").unwrap().path.inner(), "other/Sword.dds");
        assert_eq!(
            m.get_icon("icon_63").unwrap().path.inner(),
            "icons/icon_63.dds"
        );
        assert!(m.get_icon("axe").is_none());
        let mut clone = m.clone();
        clone.retain_icons(|i| i.path.inner() != "icons/sword.dds");
        assert_eq!(
            clone.get_icon("sword").unwrap().path.inner(),
            "other/Sword.dds"
        );
        // The original's shared index is untouched.
        assert_eq!(m.get_icon("sword").unwrap().path.inner(), "icons/sword.dds");
        m.clear_icons();
        assert!(m.get_icon("sword").is_none());
    }

    #[test]
    fn console_command_grants_items_perks_and_buffs_only() {
        let command = |class: &str, id: &str| {
            ModItem::new(ItemEntry::by_class(class).unwrap(), id, "x.pak:a.xml").console_command()
        };
        assert_eq!(
            command("MeleeWeapon", "sword_01").as_deref(),
            Some("wh_cheat_addItem sword_01")
        );
        assert_eq!(
            command("Food", "bread").as_deref(),
            Some("wh_cheat_addItem bread")
        );
        assert_eq!(
            command("Storm", "storm_01").as_deref(),
            Some("wh_cheat_addItem storm_01")
        );
        assert_eq!(
            command("Perk", "perk_01").as_deref(),
            Some("#player.soul:AddPerk('perk_01')")
        );
        assert_eq!(
            command("Buff", "buff_01").as_deref(),
            Some("#player.soul:AddBuff('buff_01')")
        );
        // verbatim ids: quotes/backslashes cannot break out of the Lua string
        assert_eq!(
            command("Perk", r"o'brien\test").as_deref(),
            Some(r"#player.soul:AddPerk('o\'brien\\test')")
        );
        // rows that cannot be granted, and empty ids, get no command
        assert_eq!(command("Skill", "alchemy"), None);
        assert_eq!(command("PerkBuff", "x"), None);
        assert_eq!(command("MeleeWeapon", "  "), None);
    }

    #[test]
    fn entries() {
        assert_eq!(ItemEntry::all().len(), 185);
        let perk = ItemEntry::by_class("Perk").unwrap();
        assert_eq!(
            (perk.id_key, perk.file_name, perk.parent_name),
            ("perk_id", "perk", "perks")
        );
        assert_eq!(display_name("NPCTool"), "NPC Tool");
        assert_eq!(display_name("MeleeWeapon"), "Melee Weapon");
    }
}
