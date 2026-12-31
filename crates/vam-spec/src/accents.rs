//! The colours that an app may name (full-apps FA-R346), read from `spec/page/accents.json`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

const ACCENTS_JSON: &str = include_str!("../../../spec/page/accents.json");

/// The names, in the order of the alphabet. The file maps each to its colour, which only the app
/// that draws the page uses.
pub fn accent_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        // A file that can't be read gives no name, so no app gets a colour. A test reads it.
        serde_json::from_str::<BTreeMap<String, String>>(ACCENTS_JSON)
            .map(|colours| colours.into_keys().collect())
            .unwrap_or_default()
    })
}

/// Whether `name` is one of [`accent_names`].
pub fn is_accent(name: &str) -> bool {
    accent_names().iter().any(|known| known == name)
}

/// What to do about a name that is none of them: the near one, or all of them.
pub fn accent_fix(name: &str) -> String {
    let names = accent_names().iter().map(String::as_str);
    match crate::near::nearest(name, names, 1).pop() {
        Some(near) => format!("Did you mean {near}?"),
        None => format!("Use one of {}.", accent_names().join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_has_the_eight_names_and_a_wrong_one_gets_a_near_one() {
        assert_eq!(accent_names().len(), 8);
        assert!(is_accent("teal") && !is_accent("Teal") && !is_accent("turquoise"));
        assert_eq!(accent_fix("Teal"), "Did you mean teal?");
        assert!(accent_fix("turquoise").starts_with("Use one of amber, "));
    }
}
