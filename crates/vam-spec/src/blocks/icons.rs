//! The drawings of the icons (AL-R231): `spec/page/blocks/icons.json`, the inside of the `<svg>` of
//! each icon in lucide-static 1.69. The names stand in the catalog too, which the checker reads.

use std::collections::HashMap;
use std::sync::OnceLock;

const ICONS_JSON: &str = include_str!("../../../../spec/page/blocks/icons.json");

/// The three dots of "More" in a menu (AL-R214). Only the page draws them: the catalog has no such name.
pub(super) const ELLIPSIS: (&str, &str) = (
    "ellipsis",
    r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#,
);

/// The catalog's name of the icon and its drawing. `None` for a name that is no icon.
pub(super) fn shape(name: &str) -> Option<(&'static str, &'static str)> {
    static SHAPES: OnceLock<HashMap<String, String>> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| serde_json::from_str(ICONS_JSON).unwrap_or_default());
    shapes
        .get_key_value(name)
        .map(|(name, shape)| (name.as_str(), shape.as_str()))
}
