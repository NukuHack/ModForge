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

impl ItemEntry {
    #[must_use]
    pub fn all() -> &'static [ItemEntry] {
        ENTRIES
    }
    #[must_use]
    pub fn by_class(class: &str) -> Option<&'static ItemEntry> {
        use std::collections::HashMap;
        use std::sync::OnceLock;
        static MAP: OnceLock<HashMap<&'static str, &'static ItemEntry>> = OnceLock::new();
        MAP.get_or_init(|| {
            let mut map = HashMap::new();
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
        use std::collections::HashMap;
        use std::sync::OnceLock;
        static MAP: OnceLock<HashMap<&'static str, &'static ItemEntry>> = OnceLock::new();
        MAP.get_or_init(|| {
            let mut map = HashMap::new();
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
    pub fn id_keys(&self) -> impl Iterator<Item = &'static str> {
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
}

#[must_use]
pub fn display_name(class: &str) -> String {
    let chars: Vec<char> = class.chars().collect();
    let mut out = String::new();
    for i in 0..chars.len() {
        if i > 0 {
            let (prev, cur) = (chars[i - 1], chars[i]);
            let next_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
            if (prev.is_lowercase() && cur.is_uppercase())
                || (prev.is_uppercase() && cur.is_uppercase() && next_lower)
            {
                out.push(' ');
            }
        }
        out.push(chars[i]);
    }
    out
}

/// Display names for the item-type dropdown, "All Types" first, rest sorted.
#[must_use]
pub fn all_type_display_names() -> Vec<String> {
    let mut names: Vec<String> = ItemEntry::all()
        .iter()
        .filter(|e| e.show_in_display)
        .map(|e| e.display_name())
        .collect();
    names.sort();
    names.dedup();
    let mut out = vec!["All Types".to_owned()];
    out.extend(names);
    out
}

#[must_use]
pub fn enum_values(enum_name: &str) -> Option<&'static [crate::data_tables::EnumValue]> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static MAP: OnceLock<HashMap<&'static str, &'static [crate::data_tables::EnumValue]>> =
        OnceLock::new();
    MAP.get_or_init(|| VALUE_ENUMS.iter().map(|e| (e.name, e.values)).collect())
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
        use std::collections::HashMap;
        use std::sync::OnceLock;
        static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
        MAP.get_or_init(|| {
            BUFF_PARAMS
                .iter()
                .map(|p| (p.key, p.display_name))
                .collect()
        })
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
    /// Parse a comma-separated `buff_params` value. Junk around a match is
    /// tolerated (Java used regex `find()`); bare flags and unparseable
    /// segments are preserved verbatim instead of dropped.
    #[must_use]
    pub fn parse_list(value: &str) -> Vec<BuffParam> {
        let mut out = Vec::new();
        for part in value.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            match Self::parse_one(trimmed) {
                Some(p) => out.push(p),
                None => out.push(BuffParam::Flag(trimmed.to_owned())),
            }
        }
        out
    }
    fn parse_one(part: &str) -> Option<BuffParam> {
        let chars: Vec<char> = part.chars().collect();
        // find (\w+)([+\-=*%<>!])([-+]?\d+(?:\.\d+)?)
        for start in 0..chars.len() {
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
            let key: String = chars[start..i].iter().collect();
            let num: String = chars[num_start..j].iter().collect();
            if let Ok(value) = num.parse::<f64>() {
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

#[derive(Debug, Clone, PartialEq)]
pub enum AttrValue {
    Bool(bool),
    Double(f64),
    /// enum type name, constant name, declared game value.
    /// Serializes the declared value (Java serialized the ordinal — a bug
    /// that corrupted sparse enums on round-trip; fixed here).
    Enum(&'static str, &'static str, i64),
    /// List values plus the separator the game writes them with
    /// (space for name/digit lists, comma where the data uses it).
    List(Vec<String>, char),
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
            AttrValue::Enum(_, _, v) => v.to_string(),
            AttrValue::List(items, sep) => items
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(&sep.to_string()),
            AttrValue::BuffParams(params) => params
                .iter()
                .map(|p| p.serialize())
                .collect::<Vec<_>>()
                .join(","),
            AttrValue::Str(s) | AttrValue::Uuid(s) => s.clone(),
            AttrValue::XmlNode(n) => n.render(1),
        }
    }
    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            AttrValue::Bool(_) => "Boolean",
            AttrValue::Double(_) => "Double",
            AttrValue::Enum(..) => "Enum",
            AttrValue::List(..) => "List",
            AttrValue::BuffParams(_) => "BuffParams",
            AttrValue::Str(_) => "String",
            AttrValue::Uuid(_) => "UUID",
            AttrValue::XmlNode(_) => "XmlNode",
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
    use std::collections::HashMap;
    // Thread-local first: parallel table loading interns the same
    // attribute names millions of times; even a shared RwLock read
    // per attribute serializes cores.
    thread_local! {
        static CACHE: std::cell::RefCell<HashMap<String, &'static str>> =
            std::cell::RefCell::new(HashMap::new());
    }
    if let Some(s) = CACHE.with(|c| c.borrow().get(text).copied()) {
        return s;
    }
    let interned = intern_global(text);
    CACHE.with(|c| {
        c.borrow_mut().insert(text.to_owned(), interned);
    });
    interned
}

fn intern_global(text: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{OnceLock, RwLock};
    static POOL: OnceLock<RwLock<HashSet<&'static str>>> = OnceLock::new();
    let pool = POOL.get_or_init(|| RwLock::new(HashSet::new()));
    // read-mostly: after warmup nearly every intern is a shared read,
    // so parallel table loading doesn't serialize on this lock
    if let Some(s) = pool.read().unwrap_or_else(|e| e.into_inner()).get(text) {
        return s;
    }
    let mut pool = pool.write().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = pool.get(text) {
        return s;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    pool.insert(leaked);
    leaked
}

/// Intern an attribute name in the string pool.
#[must_use]
pub fn intern_name(name: &str) -> &'static str {
    intern(name)
}

/// Seeded attribute-name -> enum type, from `Attributes.java`.
fn seeded_enum(name: &str) -> Option<&'static str> {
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
        "ArmorArchetype" => "ArmorArchetype",
        "AmmoClass" => "AmmoClass",
        "ArmorSurface" => "ArmorSurface",
        "BodyLayerType" => "BodyLayerType",
        "Class" => "WeaponClass",
        "CraftingMaterialSubtype" => "CraftingMaterialSubtype",
        "CraftingMaterialType" => "CraftingMaterialType",
        "DiceBadgeSubtype" => "DiceBadgeSubtype",
        "DiceBadgeType" => "DiceBadgeType",
        "DocumentClass" => "DocumentClass",
        "FoodSubtype" => "FoodSubtype",
        "FoodType" => "FoodType",
        "ItemCategory" => "ItemCategory",
        "ItemTag" => "ItemTag",
        "ItemUiSound" => "ItemUiSound",
        "KeySubtype" => "KeySubtype",
        "KeyType" => "KeyType",
        "MiscSubtype" => "MiscSubtype",
        "MiscType" => "MiscType",
        "NpcToolSubtype" => "NpcToolSubtype",
        "OintmentItemSubtype" => "OintmentItemSubtype",
        "OintmentItemType" => "OintmentItemType",
        "SubClass" => "WeaponSubClass",
        _ => return None,
    })
}

impl Attribute {
    #[must_use]
    pub fn new(name: &str, value: AttrValue) -> Self {
        Attribute {
            name: intern_name(name),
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
                    return Self::new(name, AttrValue::Enum(enum_name, constant, i));
                }
                if i.unsigned_abs() <= 9_007_199_254_740_992 {
                    return Self::new(name, AttrValue::Double(i as f64));
                }
                return Self::string(name, value);
            }
            // Non-integer enum value: keep verbatim rather than rewriting.
            return Self::string(name, value);
        }
        if name.len() >= 5 && name[name.len() - 5..].eq_ignore_ascii_case("class") {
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
                AttrValue::List(value.split_whitespace().map(str::to_owned).collect(), ' '),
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
                AttrValue::List(value.split_whitespace().map(str::to_owned).collect(), ' '),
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
                    && value.as_bytes().get(1).is_some_and(u8::is_ascii_digit));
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
                if base == node.tag {
                    if let Some(rest) = summary.strip_prefix(&node.tag) {
                        let rest = rest.trim_start();
                        if !rest.is_empty() {
                            return rest.to_owned();
                        }
                    }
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
#[derive(Debug, Clone)]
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
        Some(match pak.rfind('.') {
            Some(d) if d > 0 => &pak[..d],
            _ => pak,
        })
    }
    #[must_use]
    pub fn file_name(&self) -> &str {
        match self.inner.rfind('/') {
            Some(i) => &self.inner[i + 1..],
            None => self.inner,
        }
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

impl From<&str> for ItemPath {
    fn from(text: &str) -> ItemPath {
        ItemPath::parse(text)
    }
}
impl From<String> for ItemPath {
    fn from(text: String) -> ItemPath {
        ItemPath::parse(&text)
    }
}
impl From<&String> for ItemPath {
    fn from(text: &String) -> ItemPath {
        ItemPath::parse(text)
    }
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
    pub fn path_prefix(&self) -> &str {
        self.path.pak().unwrap_or("")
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
    /// First attribute whose name contains `candidate` (case-insensitive).
    #[must_use]
    pub fn find_attr(&self, candidate: &str) -> Option<&Attribute> {
        self.attributes()
            .iter()
            .find(|a| crate::util::contains_ignore_case(a.name, candidate))
    }
    #[must_use]
    pub fn find_attr_exact(&self, name: &str) -> Option<&Attribute> {
        self.attributes().iter().find(|a| a.name == name)
    }
    #[must_use]
    pub fn attr_string(&self, name: &str) -> Option<String> {
        self.find_attr_exact(name).map(|a| a.serialize())
    }
    /// Human label borrowed from the row: `perk_name`/`buff_name`/`Name`/…
    /// when present as a plain string, else the id. No allocation, for
    /// filtering/rendering thousands of rows per frame.
    #[must_use]
    pub fn display_label_ref(&self) -> &str {
        for name in ["perk_name", "buff_name", "Name", "name", "item_name"] {
            if let Some(attr) = self.find_attr_exact(name) {
                if let AttrValue::Str(v) | AttrValue::Uuid(v) = &attr.value {
                    if !v.trim().is_empty() {
                        return v;
                    }
                }
            }
        }
        &self.id
    }
    /// Human label: `perk_name`/`buff_name`/`Name`/… when present, else id.
    #[must_use]
    pub fn display_label(&self) -> String {
        // non-string name attributes (rare) still serialize as before
        for name in ["perk_name", "buff_name", "Name", "name", "item_name"] {
            if let Some(attr) = self.find_attr_exact(name) {
                if !matches!(attr.value, AttrValue::Str(_) | AttrValue::Uuid(_)) {
                    let v = attr.serialize();
                    if !v.trim().is_empty() {
                        return v;
                    }
                }
            }
        }
        self.display_label_ref().to_owned()
    }
    /// Icon reference: perks/buffs use `icon_id`, items use `IconId`.
    #[must_use]
    pub fn icon_id(&self) -> Option<String> {
        self.attr_string("icon_id")
            .or_else(|| self.attr_string("IconId"))
            .filter(|v| !v.trim().is_empty())
    }
    pub fn remove_attr_by_name(&mut self, name: &str) {
        if let Some(attrs) = self.attributes_mut() {
            attrs.retain(|a| !a.name.eq_ignore_ascii_case(name));
        }
    }
    /// (attribute name, localization key) pairs this row references,
    /// including `StringName` child elements (menu/tutorial tables).
    #[must_use]
    pub fn lang_keys(&self) -> Vec<(&'static str, String)> {
        fn collect(node: &XmlNode, out: &mut Vec<String>) {
            if let Some(key) = node.attr("StringName") {
                if !key.trim().is_empty() {
                    out.push(key.trim().to_owned());
                }
            }
            for child in &node.children {
                collect(child, out);
            }
        }
        let mut out = Vec::new();
        for attr in self.attributes() {
            match &attr.value {
                AttrValue::Str(v) if LANG_ATTR_HINTS.contains(&attr.name) => {
                    out.push((attr.name, v.clone()));
                }
                AttrValue::XmlNode(node) => {
                    let mut keys = Vec::new();
                    collect(node, &mut keys);
                    out.extend(keys.into_iter().map(|k| (attr.name, k)));
                }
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

#[derive(Debug, Clone, Default)]
pub struct ModData {
    pub items: Vec<ModItem>,
    pub config: IndexMap<String, String>,
    pub localizations: BTreeMap<Language, IndexMap<String, String>>,
    pub icons: Vec<Icon>,
    pub supports_game_versions: Vec<String>,
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub mod_version: String,
    pub created_on: String,
    pub modifies_level: bool,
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
    pub fn add_item(&mut self, item: ModItem) {
        // Same class+id already present: update it (re-adding an edited
        // item must not duplicate it or silently drop the edits).
        if let Some(slot) = self
            .items
            .iter_mut()
            .find(|i| i.entry.class == item.entry.class && i.id == item.id)
        {
            *slot = item;
        } else {
            self.items.push(item);
        }
    }
    /// Batch [`add_item`](Self::add_item): one index build instead of a
    /// linear scan per item (importing/cloning thousands of rows into a
    /// mod was O(n^2)).
    pub fn add_items(&mut self, items: impl IntoIterator<Item = ModItem>) {
        use std::collections::HashMap;
        let mut index: HashMap<(&'static str, String), usize> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| ((item.entry.class, item.id.clone()), i))
            .collect();
        for item in items {
            let key = (item.entry.class, item.id.clone());
            if let Some(&slot) = index.get(&key) {
                self.items[slot] = item;
            } else {
                index.insert(key, self.items.len());
                self.items.push(item);
            }
        }
    }
    #[must_use]
    pub fn get_item(&self, id: &str) -> Option<&ModItem> {
        self.items.iter().find(|i| i.id == id)
    }
    pub fn add_local(&mut self, lang: Language, entries: IndexMap<String, String>) {
        // Java lost the first add for a language; fixed.
        self.localizations.entry(lang).or_default().extend(entries);
    }
    #[must_use]
    pub fn get_icon(&self, key: &str) -> Option<&Icon> {
        // One pass, no allocations: this sits on the items-list render
        // path, where four linear scans with a `to_lowercase()` per
        // icon per visible row per frame made scrolling crawl.
        // Priority matches the old order: exact path, exact stem,
        // case-insensitive path, case-insensitive stem.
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
    fn attribute_create_and_serialize() {
        assert_eq!(Attribute::create("x", "true").serialize(), "true");
        assert_eq!(Attribute::create("x", "30.0").serialize(), "30");
        assert_eq!(Attribute::create("x", "-500.0").serialize(), "-500");
        assert_eq!(Attribute::create("Name", "sword").serialize(), "sword");
        assert_eq!(Attribute::create("list", "1 2 3").serialize(), "1 2 3");
        let names = Attribute::create("EquipmentSlotNames", "collar head_hood gloves");
        assert!(matches!(names.value, AttrValue::List(_, ' ')));
        assert_eq!(names.serialize(), "collar head_hood gloves");
        // sparse enum: declared value round-trips, not ordinal
        let a = Attribute::create("ArmorArchetype", "106");
        assert_eq!(a.serialize(), "106");
        let a = Attribute::create("Class", "4");
        assert!(matches!(a.value, AttrValue::Enum("WeaponClass", _, 4)));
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
            m.icons.push(Icon {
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
    fn entries() {
        assert_eq!(ItemEntry::all().len(), 185);
        let perk = ItemEntry::by_class("Perk").unwrap();
        assert_eq!(
            (perk.id_key, perk.file_name, perk.parent_name),
            ("perk_id", "perk", "perks")
        );
        assert_eq!(display_name("NPCTool"), "NPC Tool");
        assert_eq!(display_name("MeleeWeapon"), "Melee Weapon");
        assert_eq!(all_type_display_names()[0], "All Types");
    }
}
