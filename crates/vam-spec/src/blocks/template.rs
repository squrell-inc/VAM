//! Host templates: one small file per component in `spec/page/blocks/templates/`, filled by an
//! escaping writer. `{{name}}` is escaped text, `{{{name}}}` is markup built by the renderer from
//! other templates. A single pass over the template, so a value is never read as a hole. No
//! template engine.

macro_rules! templates {
    ($($name:ident => $file:literal),* $(,)?) => {
        /// The host templates, by name.
        #[cfg(test)]
        pub(crate) const TEMPLATES: &[(&str, &str)] = &[
            $(($file, include_str!(concat!("../../../../spec/page/blocks/templates/", $file, ".html")))),*
        ];
        $(#[allow(dead_code)] pub(crate) const $name: &str =
            include_str!(concat!("../../../../spec/page/blocks/templates/", $file, ".html"));)*
    };
}

templates! {
    PAGE => "page", PAGE_TITLE => "page_title", SUB => "sub", UPDATED => "updated", TOP => "top",
    SECTION => "section", SECTION_TITLE => "section_title",
    SECTION_COLLAPSED => "section_collapsed", ROW => "row", COLUMN => "column", GRID => "grid",
    TABS => "tabs", TAB_RADIO => "tab_radio", TAB_LABEL => "tab_label", TAB_PANEL => "tab_panel",
    HEADING1 => "heading1", HEADING2 => "heading2", HEADING3 => "heading3", TEXT => "text",
    STAT => "stat", STAT_DELTA => "stat_delta", STAT_HINT => "stat_hint",
    STAT_TREND => "stat_trend", BADGE => "badge",
    PROGRESS => "progress", PROGRESS_LABEL => "progress_label", KEYVALUE => "keyvalue",
    IMAGE => "image", LINK => "link", LINK_OFF => "link_off", TABLE => "table", TH => "th",
    TH_ACTIONS => "th_actions", TR => "tr", TD => "td", TD_ACTIONS => "td_actions",
    SEARCH => "search", MORE => "more", EMPTY => "empty",
    EMPTY_BOX => "empty_box", EMPTY_DRAWING => "empty_drawing", LIST => "list", LIST_ITEM => "list_item",
    CHART => "chart", CHART_LEGEND => "chart_legend", CHART_KEY => "chart_key",
    CHART_NOTE => "chart_note", FORM => "form", BUTTON_FORM => "button_form", ASK => "ask", HIDDEN => "hidden",
    SUBMIT => "submit", CONFIRM => "confirm", FIELD_INPUT => "field_input",
    FIELD_TEXTAREA => "field_textarea", FIELD_NUMBER => "field_number", FIELD_DATE => "field_date",
    FIELD_SELECT => "field_select", OPTION => "option", FIELD_TOGGLE => "field_toggle",
    HTML => "html", CARD => "card", CARD_HEAD => "card_head", CARD_TITLE => "card_title",
    ICON => "icon", ICON_SHAPE => "icon_shape", ICONS => "icons", AVATAR => "avatar",
    BANNER => "banner", BANNER_TITLE => "banner_title", COUNT => "count",
    PAGE_NAV => "page_nav", NAV_MOVE => "nav_move", SCREEN_BODY => "screen_body", PAGES => "pages", NAV => "nav", NAV_ITEM => "nav_item", NAV_LETTER => "nav_letter",
    NAV_MORE => "nav_more", NAV_REST => "nav_rest", SCREEN => "screen",
    SCREEN_TITLE => "screen_title", NONE => "none", ROW_IS => "row_is", OPENER => "opener",
    DIALOG => "dialog", DIALOG_BOX => "dialog_box", DETAIL_BOX => "detail_box", MENU => "menu",
    PART => "part", PART_MESSAGE => "part_message", PART_QUESTION => "part_question",
    FILTER => "filter", FILTER_CHOICES => "filter_choices", FILTER_CHOICE => "filter_choice",
}

/// Escapes text for HTML text and double-quoted attribute values.
pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            '\0' => o.push('\u{fffd}'),
            c => o.push(c),
        }
    }
    o
}

/// A value for one hole.
pub(crate) enum Slot<'a> {
    Text(&'a str),
    Html(&'a str),
}

/// Fills a template. A hole with no slot is left empty.
pub(crate) fn fill(tpl: &str, slots: &[(&str, Slot<'_>)]) -> String {
    let mut out = String::with_capacity(tpl.len() + 64);
    let mut rest = tpl;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (raw, open, close) = if rest.starts_with("{{{") {
            (true, 3, "}}}")
        } else {
            (false, 2, "}}")
        };
        let Some(end) = rest.find(close) else {
            out.push_str(rest);
            return out;
        };
        let name = &rest[open..end];
        for (k, v) in slots {
            if *k == name {
                match v {
                    Slot::Text(t) => out.push_str(&esc(t)),
                    Slot::Html(h) => {
                        if raw {
                            out.push_str(h)
                        } else {
                            out.push_str(&esc(h))
                        }
                    }
                }
                break;
            }
        }
        rest = &rest[end + close.len()..];
    }
    out.push_str(rest);
    out
}

/// Shorthand: `fill(T, &[("a", t("x")), ("b", h(&markup))])`.
pub(crate) fn t(s: &str) -> Slot<'_> {
    Slot::Text(s)
}
pub(crate) fn h(s: &str) -> Slot<'_> {
    Slot::Html(s)
}
