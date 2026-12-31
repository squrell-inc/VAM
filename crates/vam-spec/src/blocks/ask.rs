//! What an `Ask` may put in the message box and in the name of the new chat (TD-R51). The app
//! checks a pressed button by the same rule, in `spec/page/bridge.schema.json`.

/// The longest text, in UTF-16 units: the app counts so.
pub(super) const MAX_TEXT: usize = 200;
/// The longest name, in UTF-16 units.
pub(super) const MAX_NAME: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    Empty,
    TooLong,
    Hidden,
}

impl Fault {
    pub(super) fn text(self, max: usize) -> String {
        match self {
            Fault::Empty => "is empty".into(),
            Fault::TooLong => format!("is over {max} characters"),
            Fault::Hidden => "has a line break or another character that can't be seen".into(),
        }
    }
}

/// Line breaks, control characters, and the characters that have no shape or turn the reading
/// direction around: the person must see all that is sent. The two joiners stay, since emoji and
/// several scripts need them.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e03ff}')
}

/// Whether nothing of `words` can be seen.
pub(super) fn blank(words: &str) -> bool {
    words.chars().all(|c| {
        c.is_whitespace()
            || hidden(c)
            || matches!(
                c,
                '\u{34f}'
                    | '\u{115f}'
                    | '\u{1160}'
                    | '\u{17b4}'
                    | '\u{17b5}'
                    | '\u{200c}'
                    | '\u{200d}'
                    | '\u{2800}'
                    | '\u{3164}'
                    | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}'
            )
    })
}

/// Why `words` may not be used, if so.
pub(super) fn fault(words: &str, max: usize) -> Option<Fault> {
    if words.trim().is_empty() {
        Some(Fault::Empty)
    } else if words.encode_utf16().count() > max {
        Some(Fault::TooLong)
    } else if words.chars().any(hidden) {
        Some(Fault::Hidden)
    } else {
        None
    }
}

/// The part of a string that is not filled in, and whether a value is filled in.
pub(super) fn written(s: &str) -> (String, bool) {
    let (mut words, mut filled) = (String::new(), false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '{' | '}') && chars.peek() == Some(&c) {
            chars.next();
            words.push(c);
        } else if c == '{' {
            filled = true;
            chars.by_ref().find(|&c| c == '}');
        } else {
            words.push(c);
        }
    }
    (words, filled)
}
