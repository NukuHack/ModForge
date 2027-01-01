//! Generic item model: every game table row is a [`ModItem`] whose kind is
//! an [`ItemEntry`] from the registry table, with typed attributes.

pub use crate::data_tables::{display_name, BuffOp, ItemEntry};
use crate::data_tables::{BUFF_PARAMS, VALUE_ENUMS};
use crate::language::Language;
use crate::util::{format_double, format_double_java, is_uuid, parse_double, stem_of};
use crate::xml::trivia::TypedTrivia;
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
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ListSeparator::Space => " ",
            ListSeparator::Comma => ",",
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
        if is_uuid(value) {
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

/// True when an item identity is empty, or a composite
/// identity (`perk_id+forward_perk_id`) has an empty part.
/// See [`ModItem::has_empty_identity`].
#[must_use]
pub fn empty_identity_id(id: &str) -> bool {
    id.split('+').any(|part| part.trim().is_empty())
}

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
    /// Official-tool template placeholder: a table row whose
    /// identity id (or any part of a composite id) is empty.
    /// Such rows are not data — every perk mod shipping the
    /// same empty `<perk perk_id=""/>` template merged into
    /// duplicate-id keep-both `_dup` paks whose tiny template
    /// tables shadowed the real ones in game (lexicographic
    /// pak order, last copy wins). They never load as items,
    /// never merge, never export. File-handler documents
    /// (storm, weapon classes) are whole files, not rows.
    #[must_use]
    pub fn has_empty_identity(&self) -> bool {
        !self.entry.is_file_handler() && empty_identity_id(&self.id)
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
    /// when present as a plain string, else the id. A STORM
    /// document is labelled by its inner path instead: its
    /// id is a generated `storm_<hex>` with no meaning to
    /// read (the id stays available where identity matters —
    /// copy-id, delete confirm, details). No allocation, for
    /// filtering/rendering thousands of rows per frame.
    #[must_use]
    pub fn display_label_ref(&self) -> &str {
        if self.is_storm() && !self.path.inner().is_empty() {
            return self.path.inner();
        }
        // One pass over the attributes (filtering scans every row):
        // remember the first occurrence of each label name, in
        // priority order, then pick the first usable one.
        const NAMES: [&str; 5] = ["perk_name", "buff_name", "Name", "name", "item_name"];
        // First occurrence per name wins, usable or not.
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
    /// Human label: `perk_name`/`buff_name`/`Name`/… when
    /// present, else id; a STORM document by its inner path
    /// (see [`Self::display_label_ref`]).
    #[must_use]
    pub fn display_label(&self) -> String {
        if self.is_storm() {
            return self.display_label_ref().to_owned();
        }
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

/// One pak entry held in memory because no parsed pool
/// represents it: DDS/split parts, Lua, .adb, .mtl, .ent,
/// audio, generic XML, patch `.tbl`, unknown binary — all
/// of it. A full load holds every such entry, so deleting
/// the mod folder after loading cannot lose content:
/// export and merge fill from memory whatever disk no
/// longer has (disk stays authoritative when present).
/// Loose files are held separately ([`HeldLooseFile`]):
/// mixing them in here would silently change loose-vs-pak
/// precedence on export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedEntry {
    /// Mod-relative destination, slash form, canonical
    /// casing: `Data/...`, `Localization/...`, or a root
    /// file (`mod.xml`, merged-output copies).
    pub dest: String,
    /// Pak the entry was read from, mod-relative slash
    /// path (`Data/Tables.pak`, `Localization/English.pak`,
    /// a root pak's bare filename); `None` for merged
    /// output copies, which have no origin pak. The stem
    /// preserves export pak grouping and lets pak merge
    /// reconstruct its sources from memory.
    pub origin: Option<String>,
    /// Entry bytes, shared on clone.
    pub data: std::sync::Arc<[u8]>,
}

impl CarriedEntry {
    #[must_use]
    pub fn new(dest: String, origin: Option<String>, data: Vec<u8>) -> Self {
        Self {
            dest,
            origin,
            data: data.into(),
        }
    }
    /// Destination top folder (`Data`/`Localization`), or
    /// `""` for a root file.
    #[must_use]
    pub fn top(&self) -> &str {
        // Canonical spelling out, whatever casing the dest
        // was authored with (`localization/…` is the same
        // top); inner() slices by the canonical length,
        // which case variants share.
        match self.dest.split_once('/') {
            Some((top, _)) if top.eq_ignore_ascii_case("Data") => "Data",
            Some((top, _)) if top.eq_ignore_ascii_case("Localization") => "Localization",
            _ => "",
        }
    }
    /// Inner path below the top folder (the whole dest
    /// for a root file).
    #[must_use]
    pub fn inner(&self) -> &str {
        match self.top() {
            "" => &self.dest,
            top => &self.dest[top.len() + 1..],
        }
    }
    /// Origin pak filename (`Tables.pak`), when known.
    #[must_use]
    pub fn origin_pak_name(&self) -> Option<&str> {
        self.origin
            .as_deref()
            .map(|o| o.rsplit('/').next().unwrap_or(o))
    }
    /// Origin pak stem (`Tables`), when known.
    #[must_use]
    pub fn origin_stem(&self) -> Option<&str> {
        self.origin_pak_name().map(|name| {
            if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".pak") {
                &name[..name.len() - 4]
            } else {
                name
            }
        })
    }
}

/// One loose file held in memory by a full load: every
/// non-pak file under `Data/`/`Localization/` plus root
/// files (manifest/config excluded — the model generates
/// those). Distinct from [`CarriedEntry`] on purpose:
/// export/Browser fall back to these bytes only when the
/// disk file is gone, so loose-vs-pak precedence and
/// packing semantics are exactly the disk ones whenever
/// the folder still exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLooseFile {
    /// Mod-relative destination, slash form, canonical
    /// top casing: `Data/...`, `Localization/...`, or a
    /// root filename.
    pub dest: String,
    /// File bytes, shared on clone.
    pub data: std::sync::Arc<[u8]>,
}

impl HeldLooseFile {
    #[must_use]
    pub fn new(dest: String, data: Vec<u8>) -> Self {
        Self {
            dest,
            data: data.into(),
        }
    }
    /// Destination top folder (`Data`/`Localization`), or
    /// `""` for a root file.
    #[must_use]
    pub fn top(&self) -> &str {
        match self.dest.split_once('/') {
            Some((top, _)) if top.eq_ignore_ascii_case("Data") => "Data",
            Some((top, _)) if top.eq_ignore_ascii_case("Localization") => "Localization",
            _ => "",
        }
    }
    /// Inner path below the top folder (the whole dest
    /// for a root file).
    #[must_use]
    pub fn inner(&self) -> &str {
        match self.top() {
            "" => &self.dest,
            top => &self.dest[top.len() + 1..],
        }
    }
}

/// Trivia backing for one source table file (round-trip
/// stage 4): the exact-projection document the rows at
/// `source` were loaded from. Export patches edited rows
/// into it when every row staging to one output file
/// came from this single source file; multi-source
/// staging (merge, several files consolidating),
/// duplicate-row `_dup` splits and forgiving-loader-only
/// shapes fall back to the canonical table writer with
/// the stage-1 lossy warnings. Backings are per file,
/// never shared across mods: a merged mod carries none.
#[derive(Debug, Clone)]
pub struct TableTrivia {
    pub source: ItemPath,
    pub trivia: TypedTrivia,
}

/// How much of a mod is in memory. The mods scan loads
/// `Metadata` only (manifest + config + content
/// inventory); a `Full` load additionally holds the
/// parsed item/localization/icon pools AND every pak
/// entry no pool represents ([`CarriedEntry`]) and every
/// loose file ([`HeldLooseFile`]), so the
/// mod can be exported or merged after its folder is
/// deleted. Full loads happen on demand
/// (`ensure_content_loaded`) when a page or operation
/// actually needs them. New, merged and base-game mods
/// are `Full`: their in-memory content is authoritative,
/// so that is the default. Anything that reads or
/// mutates the pools must ensure `Full` first — an empty
/// `Metadata` pool is "not loaded", never "the mod has
/// none".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModLoadLevel {
    Metadata,
    #[default]
    Full,
}

#[derive(Debug, Default)]
pub struct ModData {
    pub items: Vec<ModItem>,
    /// Per-source-file table trivia backings (see
    /// [`TableTrivia`]); empty for merged/programmatic
    /// mods and the base game (streaming load).
    pub table_trivia: Vec<TableTrivia>,
    pub config: IndexMap<String, String>,
    pub localizations: BTreeMap<Language, IndexMap<String, String>>,
    /// Per-language single-source localization trivia
    /// backings (stage 4): edited export patches only
    /// edited rows into the source table. Empty for
    /// merged/programmatic mods, multi-file languages
    /// and the base game.
    pub localization_trivia: BTreeMap<Language, TypedTrivia>,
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
    /// Parsed `mod.manifest` root as loaded (or as last
    /// validly text-edited in the mod form): the carrier
    /// for manifest content the fields above do not
    /// represent — unknown elements/attributes anywhere
    /// in the tree. Known-field elements inside it are a
    /// stale copy; render/write patch them from the
    /// fields, so the fields stay the one source of truth
    /// for what they represent and the tree for the rest.
    /// `None` for new/merged/programmatic mods that never
    /// had a manifest parsed: write then patches the
    /// on-disk manifest (preserving its unknowns) or
    /// renders the canonical one, as before.
    pub manifest_tree: Option<XmlNode>,
    /// Trivia backing for the manifest document
    /// `manifest_tree` was parsed from (stage 4): an
    /// edited save patches known fields into the
    /// original bytes, so comments/formatting/encoding
    /// survive. `None` for new/merged/programmatic mods
    /// and forgiving-loader-only shapes (canonical
    /// render + lossy warnings).
    pub manifest_trivia: Option<TypedTrivia>,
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
    /// Metadata vs full pool load (see [`ModLoadLevel`]).
    pub load_level: ModLoadLevel,
    /// All-kinds file inventory of the mod folder (scripts,
    /// adb, textures, …), filled by both load levels from
    /// loose files + pak central directories. This is what
    /// makes a Lua/.adb-only mod visibly non-empty before
    /// its pools load.
    pub content: crate::inventory::ModContentCounts,
    /// Pak entries no pool represents, held as bytes by a
    /// full load (see [`CarriedEntry`]). Empty on a
    /// metadata load: the scan counts, it does not hold.
    pub carried: Vec<CarriedEntry>,
    /// Loose files held as bytes by a full load (see
    /// [`HeldLooseFile`]). Empty on a metadata load.
    pub held_loose: Vec<HeldLooseFile>,
    /// Total pak file bytes in the mod folder, recorded
    /// by the inventory at both load levels (file sizes,
    /// no decompression): the >1 GiB full-load guard input.
    pub pak_bytes: u64,
    /// Total loose (non-pak) file bytes under
    /// `Data/`/`Localization/` + root, recorded by the
    /// inventory: with `pak_bytes`, the >1 GiB full-load
    /// guard input now that loose files are held too.
    pub loose_bytes: u64,
    /// Largest single loose file `(dest, bytes)`: the
    /// >100 MiB load warning names it, like a pak.
    pub largest_loose: Option<(String, u64)>,
    /// Largest single pak `(filename, bytes)`: the
    /// >100 MiB load warning names it.
    pub largest_pak: Option<(String, u64)>,
    /// The user confirmed loading this mod into memory
    /// despite its size (GUI popup / CLI flag). Without
    /// it, a >1 GiB mod refuses full load and stays
    /// metadata — never a silent multi-GB RAM grab.
    pub allow_large_load: bool,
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
            table_trivia: self.table_trivia.clone(),
            config: self.config.clone(),
            localizations: self.localizations.clone(),
            localization_trivia: self.localization_trivia.clone(),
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
            manifest_tree: self.manifest_tree.clone(),
            manifest_trivia: self.manifest_trivia.clone(),
            load_warnings: self.load_warnings.clone(),
            skipped_pak_entries: self.skipped_pak_entries,
            source_folder: self.source_folder.clone(),
            target_folder: self.target_folder.clone(),
            load_level: self.load_level,
            content: self.content,
            carried: self.carried.clone(),
            held_loose: self.held_loose.clone(),
            pak_bytes: self.pak_bytes,
            loose_bytes: self.loose_bytes,
            largest_loose: self.largest_loose.clone(),
            largest_pak: self.largest_pak.clone(),
            allow_large_load: self.allow_large_load,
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
    /// Pools not loaded yet (metadata scan only).
    #[must_use]
    pub const fn is_metadata(&self) -> bool {
        matches!(self.load_level, ModLoadLevel::Metadata)
    }
    /// Any parsed pool content in memory (items, config,
    /// localization text, icons, carried pak entries).
    #[must_use]
    pub fn has_loaded_content(&self) -> bool {
        !self.items.is_empty()
            || !self.config.is_empty()
            || self.localizations.values().any(|m| !m.is_empty())
            || !self.icons.is_empty()
            || !self.carried.is_empty()
            || !self.held_loose.is_empty()
    }
    /// Bytes held in carried pak entries (the RAM cost of
    /// a full load beyond the pools).
    #[must_use]
    pub fn carried_bytes(&self) -> usize {
        self.carried.iter().map(|e| e.data.len()).sum()
    }
    /// Bytes held in loose files (the other RAM cost of a
    /// full load beyond the pools).
    #[must_use]
    pub fn held_loose_bytes(&self) -> usize {
        self.held_loose.iter().map(|e| e.data.len()).sum()
    }
    /// On-disk bytes a full load would hold (paks + loose
    /// files): the >1 GiB guard input.
    #[must_use]
    pub const fn load_bytes(&self) -> u64 {
        self.pak_bytes + self.loose_bytes
    }
    /// Any content at all: parsed pools or inventoried
    /// files. A script/adb-only mod is content even with
    /// empty pools — merge must never call it empty.
    #[must_use]
    pub fn has_any_content(&self) -> bool {
        self.has_loaded_content() || !self.content.is_empty()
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
    /// Drain the icon pool (ensure-content transplant).
    pub(crate) fn take_icons(&mut self) -> Vec<Icon> {
        self.icon_index.take();
        std::mem::take(&mut self.icons)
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
mod tests;
