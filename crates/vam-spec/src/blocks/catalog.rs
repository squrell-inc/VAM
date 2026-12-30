//! The component catalog: `spec/page/blocks/catalog.json`, generated once from the prototype
//! table and read here. The digest of that file goes with every checked program.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The catalog file, as shipped.
pub const CATALOG_JSON: &str = include_str!("../../../../spec/page/blocks/catalog.json");

/// A prop's type word (grammar.md section 8 and the prototype's table).
#[derive(Debug, Clone, PartialEq)]
pub enum PropType {
    Text,
    Str,
    Name,
    Value,
    Num,
    Bool,
    BoolV,
    Int(i64, i64),
    Enum(Vec<String>),
    Tone,
    TonMap,
    Size,
    Gap,
    /// One of [`Catalog::icons`], or a value that holds one.
    Icon,
    Children,
    Source,
    Cols,
    Tabs,
    /// The 2 to 8 screens of a menu (AL-R210).
    Screens,
    Fields,
    Buttons,
    /// The 1 to 3 buttons and links beside a title (AL-R246).
    Actions,
    /// The 1 to 8 buttons and links of a `Menu` (AL-R311).
    MenuItems,
    /// The `Detail` that a row of a list opens (AL-R320).
    Detail,
    Template,
    Cell,
    Series,
    Field,
    FieldNum,
    StrList,
    Options,
    Vmap,
    Url,
    Asset,
    Html,
    Cond,
}

impl PropType {
    fn parse(s: &str) -> Result<PropType, String> {
        if let Some(r) = s.strip_prefix("int:") {
            let (a, b) = r
                .split_once('-')
                .ok_or_else(|| format!("bad range in {s}"))?;
            let p = |x: &str| x.parse::<i64>().map_err(|_| format!("bad range in {s}"));
            return Ok(PropType::Int(p(a)?, p(b)?));
        }
        if let Some(r) = s.strip_prefix("enum:") {
            return Ok(PropType::Enum(r.split('|').map(str::to_string).collect()));
        }
        Ok(match s {
            "text" => PropType::Text,
            "string" => PropType::Str,
            "name" => PropType::Name,
            "value" => PropType::Value,
            "num" => PropType::Num,
            "bool" => PropType::Bool,
            "boolv" => PropType::BoolV,
            "tone" => PropType::Tone,
            "tonemap" => PropType::TonMap,
            "size" => PropType::Size,
            "gap" => PropType::Gap,
            "icon" => PropType::Icon,
            "children" => PropType::Children,
            "source" => PropType::Source,
            "cols" => PropType::Cols,
            "tabs" => PropType::Tabs,
            "screens" => PropType::Screens,
            "fields" => PropType::Fields,
            "buttons" => PropType::Buttons,
            "actions" => PropType::Actions,
            "menuitems" => PropType::MenuItems,
            "detail" => PropType::Detail,
            "template" => PropType::Template,
            "cell" => PropType::Cell,
            "series" => PropType::Series,
            "field" => PropType::Field,
            "fieldnum" => PropType::FieldNum,
            "strlist" => PropType::StrList,
            "options" => PropType::Options,
            "vmap" => PropType::Vmap,
            "url" => PropType::Url,
            "asset" => PropType::Asset,
            "html" => PropType::Html,
            "cond" => PropType::Cond,
            other => return Err(format!("unknown prop type '{other}'")),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropSpec {
    pub name: String,
    pub ty: PropType,
    pub required: bool,
    pub default: Option<serde_json::Value>,
    /// Only in an app with screens (full-apps FA-R243).
    pub screens: bool,
}

/// Where a component may stand (grammar.md section 8, `not_allowed_here`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Root,
    Tabs,
    /// The only child of the `Page` of an app.
    Menu,
    /// In a `Nav`.
    Screens,
    Columns,
    FormField,
    NotInForm,
    NotInRow,
    /// Anywhere in an app, never in a card.
    App,
    /// `Dialog` and `Menu`: in an app, outside a pop-up (AL-R310, R311).
    PopUp,
    /// Outside a row, a pop-up and another `Filter` (AL-R330).
    Filter,
    /// Only as the `detail` of a `Table` or a `List`.
    Detail,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub name: String,
    pub group: String,
    pub painted: bool,
    pub field: bool,
    pub placement: Option<Placement>,
    /// Required props that may be written by position, in order.
    pub positional: Vec<String>,
    /// Common props (`when`, `span`) are not listed here; see [`Catalog::common`].
    pub props: Vec<PropSpec>,
    /// Only in an app with screens.
    pub screens: bool,
}

impl Component {
    pub fn prop(&self, name: &str) -> Option<&PropSpec> {
        self.props.iter().find(|p| p.name == name)
    }

    /// `Stat(label, value, delta:, good:, hint:, tone:)`.
    pub fn signature(&self) -> String {
        let opt: Vec<String> = self
            .props
            .iter()
            .filter(|p| !p.screens && !self.positional.contains(&p.name))
            .map(|p| format!("{}:", p.name))
            .collect();
        let mut parts = self.positional.clone();
        parts.extend(opt);
        format!("{}({})", self.name, parts.join(", "))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormatSpec {
    pub name: String,
    /// `number` or `string`: what the first argument is.
    pub first: String,
    /// Types of the optional further arguments (`string`, `int:0-6`).
    pub args: Vec<String>,
    pub doc: String,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub tones: Vec<String>,
    pub sizes: Vec<String>,
    pub gaps: Vec<String>,
    /// The names of `icons.json`. One that is here stays (AL-R231).
    pub icons: Vec<String>,
    pub token_hints: BTreeMap<String, String>,
    /// Common words for an icon that has another name.
    pub icon_hints: BTreeMap<String, String>,
    pub style_props: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub common: Vec<PropSpec>,
    pub field_components: Vec<String>,
    pub cell_components: Vec<String>,
    pub formats: Vec<FormatSpec>,
    /// In catalog order.
    pub components: Vec<Component>,
}

impl Catalog {
    pub fn component(&self, name: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.name == name)
    }
    pub fn format(&self, name: &str) -> Option<&FormatSpec> {
        self.formats.iter().find(|f| f.name == name)
    }
}

#[derive(Deserialize)]
struct RawProp {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    default: Option<serde_json::Value>,
    #[serde(default)]
    screens: bool,
}

#[derive(Deserialize)]
struct RawComponent {
    name: String,
    group: String,
    painted: bool,
    #[serde(default)]
    field: bool,
    #[serde(default)]
    placement: Option<String>,
    positional: Vec<String>,
    props: Vec<RawProp>,
    #[serde(default)]
    screens: bool,
}

#[derive(Deserialize)]
struct RawTokens {
    tone: Vec<String>,
    size: Vec<String>,
    gap: Vec<String>,
    // The frozen copy of the catalog is older than the icons.
    #[serde(default)]
    icon: Vec<String>,
}

#[derive(Deserialize)]
struct RawFormat {
    name: String,
    first: String,
    args: Vec<String>,
    doc: String,
}

#[derive(Deserialize)]
struct Raw {
    tokens: RawTokens,
    token_hints: BTreeMap<String, String>,
    #[serde(default)]
    icon_hints: BTreeMap<String, String>,
    style_props: Vec<String>,
    aliases: BTreeMap<String, String>,
    common_props: Vec<RawProp>,
    field_components: Vec<String>,
    cell_components: Vec<String>,
    formats: Vec<RawFormat>,
    components: Vec<RawComponent>,
}

fn prop(r: RawProp) -> Result<PropSpec, String> {
    Ok(PropSpec {
        ty: PropType::parse(&r.ty)?,
        name: r.name,
        required: r.required,
        default: r.default,
        screens: r.screens,
    })
}

/// Reads a catalog file's text.
pub fn parse_catalog(json: &str) -> Result<Catalog, String> {
    let raw: Raw = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut components = Vec::new();
    for c in raw.components {
        let name = c.name;
        let placement = match c.placement.as_deref() {
            None => None,
            Some("root") => Some(Placement::Root),
            Some("tabs") => Some(Placement::Tabs),
            Some("menu") => Some(Placement::Menu),
            Some("screens") => Some(Placement::Screens),
            Some("columns") => Some(Placement::Columns),
            Some("form_field") => Some(Placement::FormField),
            Some("not_in_form") => Some(Placement::NotInForm),
            Some("not_in_row") => Some(Placement::NotInRow),
            Some("app") => Some(Placement::App),
            Some("pop_up") => Some(Placement::PopUp),
            Some("filter") => Some(Placement::Filter),
            Some("detail") => Some(Placement::Detail),
            Some(o) => return Err(format!("{name}: unknown placement '{o}'")),
        };
        let props = c
            .props
            .into_iter()
            .map(prop)
            .collect::<Result<Vec<_>, _>>()?;
        components.push(Component {
            name,
            group: c.group,
            painted: c.painted,
            field: c.field,
            placement,
            positional: c.positional,
            props,
            screens: c.screens,
        });
    }
    let mut formats = Vec::new();
    for f in raw.formats {
        formats.push(FormatSpec {
            name: f.name,
            first: f.first,
            args: f.args,
            doc: f.doc,
        });
    }
    Ok(Catalog {
        tones: raw.tokens.tone,
        sizes: raw.tokens.size,
        gaps: raw.tokens.gap,
        icons: raw.tokens.icon,
        token_hints: raw.token_hints,
        icon_hints: raw.icon_hints,
        style_props: raw.style_props,
        aliases: raw.aliases,
        common: raw
            .common_props
            .into_iter()
            .map(prop)
            .collect::<Result<Vec<_>, _>>()?,
        field_components: raw.field_components,
        cell_components: raw.cell_components,
        formats,
        components,
    })
}

/// The shipped catalog, read once.
pub fn catalog() -> Result<&'static Catalog, String> {
    static CAT: OnceLock<Result<Catalog, String>> = OnceLock::new();
    CAT.get_or_init(|| parse_catalog(CATALOG_JSON))
        .as_ref()
        .map_err(Clone::clone)
}

/// SHA-256 (lowercase hex) of the catalog file, stored with each page version (as `jig::catalog_digest`).
pub fn catalog_digest() -> String {
    Sha256::digest(CATALOG_JSON.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
