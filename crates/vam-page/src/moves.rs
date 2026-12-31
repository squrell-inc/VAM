//! The moves of a drawn page of an app with screens: what a test can follow (full-apps FA-R392).

use html5ever::tendril::TendrilSink;
use html5ever::{parse_document, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// One element that sends a move, `go_<screen>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    pub screen: String,
    /// The hidden values it sends, as text.
    pub values: Vec<(String, String)>,
    /// An entry of the menu.
    pub menu: bool,
    /// A form with fields to fill: a search.
    pub fields: bool,
}

/// Every move in `body`, in the order of the page.
pub fn moves(body: &str) -> Vec<Moved> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(body);
    let mut found = Vec::new();
    walk(&dom.document, &mut found);
    found
}

fn attr(node: &Handle, name: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    let attrs = attrs.borrow();
    let found = attrs.iter().find(|a| &*a.name.local == name)?;
    Some(found.value.to_string())
}

fn tag(node: &Handle) -> &str {
    match &node.data {
        NodeData::Element { name, .. } => &name.local,
        _ => "",
    }
}

/// The inputs of a form.
fn inputs(node: &Handle, moved: &mut Moved) {
    for child in node.children.borrow().iter() {
        match tag(child) {
            "input" => match attr(child, "type").as_deref() {
                Some("hidden") => {
                    if let Some(name) = attr(child, "name") {
                        let value = attr(child, "value").unwrap_or_default();
                        moved.values.push((name, value));
                    }
                }
                Some("submit" | "button") => {}
                _ => moved.fields = true,
            },
            "select" | "textarea" => moved.fields = true,
            _ => inputs(child, moved),
        }
    }
}

fn walk(node: &Handle, found: &mut Vec<Moved>) {
    let action = attr(node, "data-vam-action");
    if let Some(screen) = action.as_deref().and_then(|a| a.strip_prefix("go_")) {
        let mut moved = Moved {
            screen: screen.to_string(),
            ..Moved::default()
        };
        if tag(node) == "form" {
            inputs(node, &mut moved);
        } else {
            moved.menu = attr(node, "name").as_deref() == Some("menu");
        }
        found.push(moved);
        return;
    }
    for child in node.children.borrow().iter() {
        walk(child, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_entries_forms_and_searches_are_told_apart() {
        let body = concat!(
            r#"<button data-vam-action="go_notes" name="menu" value="notes">Notes</button>"#,
            r#"<form data-vam-action="go_person"><input type="hidden" name="id" value="2">"#,
            r#"<button type="submit">Open</button></form>"#,
            r#"<form data-vam-action="go_people"><label><input type="text" name="q"></label></form>"#,
            r#"<form data-vam-action="add"><input type="text" name="x"></form>"#,
        );
        let found = moves(body);
        let told: Vec<(&str, bool, bool, usize)> = found
            .iter()
            .map(|m| (m.screen.as_str(), m.menu, m.fields, m.values.len()))
            .collect();
        assert_eq!(
            told,
            [
                ("notes", true, false, 0),
                ("person", false, false, 1),
                ("people", false, true, 0)
            ]
        );
    }
}
