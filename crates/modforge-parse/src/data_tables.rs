//! Data tables carried over verbatim from the original implementation.
//! Values, gaps and
//! misspellings are intentional: they mirror the game's data.

#[derive(Debug, Clone, Copy)]
pub struct EnumValue {
    pub name: &'static str,
    pub value: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct ValueEnum {
    pub name: &'static str,
    pub values: &'static [EnumValue],
}

mod value_enums;
pub use value_enums::VALUE_ENUMS;

#[derive(Debug, Clone, Copy)]
pub struct ItemCategory {
    pub constant: &'static str,
    pub instanceable: bool,
}

impl ItemCategory {
    const fn new(constant: &'static str, instanceable: bool) -> Self {
        Self {
            constant,
            instanceable,
        }
    }
}

mod item_categories;
pub use item_categories::ITEM_CATEGORY_INSTANCEABLE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LanguageInfo {
    pub constant: &'static str,
    /// English name, used in `<Name>_xml.pak` file names.
    pub name: &'static str,
    pub display_name: &'static str,
    pub iso_code: &'static str,
    pub value: i64,
}

impl LanguageInfo {
    const fn new(
        constant: &'static str,
        name: &'static str,
        display_name: &'static str,
        iso_code: &'static str,
        value: i64,
    ) -> Self {
        Self {
            constant,
            name,
            display_name,
            iso_code,
            value,
        }
    }
}

mod languages;
pub use languages::LANGUAGES;

/// Buff math operation: the symbol used in `buff_params` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuffOp {
    Add,
    Sub,
    Set,
    Mul,
    Percent,
    Less,
    Greater,
    Not,
}

impl BuffOp {
    pub const ALL: [BuffOp; 8] = [
        BuffOp::Add,
        BuffOp::Sub,
        BuffOp::Set,
        BuffOp::Mul,
        BuffOp::Percent,
        BuffOp::Less,
        BuffOp::Greater,
        BuffOp::Not,
    ];
    #[must_use]
    pub fn info(self) -> &'static MathOperation {
        &MATH_OPERATIONS[self as usize]
    }
    #[must_use]
    pub fn as_char(self) -> char {
        self.info().symbol
    }
    #[must_use]
    pub fn from_char(c: char) -> Option<BuffOp> {
        BuffOp::ALL.into_iter().find(|op| op.as_char() == c)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MathOperation {
    pub op: BuffOp,
    pub constant: &'static str,
    pub symbol: char,
    pub value: i64,
    pub name: &'static str,
}

impl MathOperation {
    const fn new(
        op: BuffOp,
        constant: &'static str,
        symbol: char,
        value: i64,
        name: &'static str,
    ) -> Self {
        Self {
            op,
            constant,
            symbol,
            value,
            name,
        }
    }
}

mod math_operations;
pub use math_operations::MATH_OPERATIONS;

#[derive(Debug, Clone, Copy)]
pub struct BuffParamInfo {
    pub constant: &'static str,
    pub key: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
}

impl BuffParamInfo {
    const fn new(
        constant: &'static str,
        key: &'static str,
        display_name: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            constant,
            key,
            display_name,
            description,
        }
    }
}

mod buff_params;
pub use buff_params::BUFF_PARAMS;

#[derive(Debug, Clone, Copy)]
pub struct FieldInfoEntry {
    pub attribute: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    /// `None` = no help text.
    pub help: Option<&'static str>,
    pub scale: f64,
    /// `None` = unitless.
    pub unit: Option<&'static str>,
}

impl FieldInfoEntry {
    const fn new(
        attribute: &'static str,
        label: &'static str,
        group: &'static str,
        help: Option<&'static str>,
        scale: f64,
        unit: Option<&'static str>,
    ) -> Self {
        Self {
            attribute,
            label,
            group,
            help,
            scale,
            unit,
        }
    }
}

mod field_info;
pub use field_info::FIELD_INFO;

/// One game table kind. Items hold a `&'static ItemEntry` pointer into
/// [`ENTRIES`] instead of a clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemEntry {
    pub class: &'static str,
    pub id_key: &'static str,
    pub file_name: &'static str,
    pub xml_obj_name: &'static str,
    pub parent_name: &'static str,
    /// `version` attribute of the parent table element in the game
    /// data (ItemClasses is 8, Shops 5, most tables 1).
    pub table_version: &'static str,
    pub show_in_display: bool,
    pub is_tree: bool,
}

impl ItemEntry {
    // One argument per column of the registry row.
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per registry column"
    )]
    const fn new(
        class: &'static str,
        id_key: &'static str,
        file_name: &'static str,
        xml_obj_name: &'static str,
        parent_name: &'static str,
        table_version: &'static str,
        show_in_display: bool,
        is_tree: bool,
    ) -> Self {
        Self {
            class,
            id_key,
            file_name,
            xml_obj_name,
            parent_name,
            table_version,
            show_in_display,
            is_tree,
        }
    }
}

impl ItemEntry {
    #[must_use]
    pub fn all() -> &'static [ItemEntry] {
        ENTRIES
    }
    #[must_use]
    pub fn by_class(class: &str) -> Option<&'static ItemEntry> {
        static MAP: std::sync::OnceLock<crate::util::FastMap<&'static str, &'static ItemEntry>> =
            std::sync::OnceLock::new();
        MAP.get_or_init(|| {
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
        static MAP: std::sync::OnceLock<crate::util::FastMap<&'static str, &'static ItemEntry>> =
            std::sync::OnceLock::new();
        MAP.get_or_init(|| {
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
    pub fn id_of(&self, element: &crate::xml::XmlNode) -> String {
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

/// The registry of known game tables.
mod entries;
pub use entries::ENTRIES;
#[cfg(test)]
mod tests;
