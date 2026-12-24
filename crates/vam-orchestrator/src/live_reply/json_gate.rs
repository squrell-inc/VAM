//! Which part of a reply may be shown while it is written: JSON that may be a tool call written
//! as text waits.
//!
//! Only outermost objects are judged: `{`, optional whitespace, `"`. Any other brace is prose.
//! An object whose first key is one that tool calls use waits until it is complete; the shared
//! parser then reads it alone. No call: it is shown. A call: it and everything after it waits
//! until the reply ends.

use vam_spec::text_tool_calls::extract_tool_calls_from_text;

/// The first keys that tool calls written as text start with.
const CALL_KEYS: [&str; 7] = [
    "name",
    "tool",
    "cmd",
    "tool_input",
    "arguments",
    "args",
    "parameters",
];

/// Where the reader is inside an object, as the parser counts braces.
struct Object {
    depth: u32,
    in_string: bool,
    escaped: bool,
}

impl Object {
    /// The reader inside the first key of an object.
    fn in_first_key(escaped: bool) -> Self {
        Self {
            depth: 1,
            in_string: true,
            escaped,
        }
    }

    /// True when `c` closes the object.
    fn closes(&mut self, c: char) -> bool {
        if self.in_string {
            if self.escaped {
                self.escaped = false;
            } else if c == '\\' {
                self.escaped = true;
            } else if c == '"' {
                self.in_string = false;
            }
            return false;
        }
        match c {
            '"' => self.in_string = true,
            '{' => self.depth += 1,
            '}' => {
                self.depth -= 1;
                return self.depth == 0;
            }
            _ => {}
        }
        false
    }
}

enum State {
    /// In prose.
    Outside,
    /// After `{` and whitespace only.
    Opened,
    /// In a first key that can still become a call key.
    Key(String),
    /// In an object that is not judged further and is shown as it is written.
    Shown(Object),
    /// In an object that starts like a call and waits to be complete.
    Held(Object),
    /// A call was read: nothing more is shown before the reply ends.
    Blocked,
}

pub(crate) struct JsonGate {
    state: State,
    /// Bytes of the reply read.
    seen: usize,
    /// Where the object that is being judged, or held, starts.
    start: usize,
    /// That object's text so far.
    object: String,
}

impl Default for JsonGate {
    fn default() -> Self {
        Self {
            state: State::Outside,
            seen: 0,
            start: 0,
            object: String::new(),
        }
    }
}

impl JsonGate {
    /// Reads the next piece of the reply.
    pub(crate) fn push(&mut self, piece: &str) {
        for c in piece.chars() {
            self.read(c);
            self.seen += c.len_utf8();
        }
    }

    fn holding(&self) -> bool {
        matches!(
            self.state,
            State::Opened | State::Key(_) | State::Held(_) | State::Blocked
        )
    }

    /// The reply may be shown up to this byte offset.
    pub(crate) fn limit(&self) -> usize {
        if self.holding() {
            self.start
        } else {
            self.seen
        }
    }

    /// The limit once the reply has ended. `calls_read_from_text` says whether the log took
    /// tool calls from the reply's text: then what waits is never shown, else all of it is.
    pub(crate) fn final_limit(&self, calls_read_from_text: bool) -> usize {
        if calls_read_from_text && self.holding() {
            self.start
        } else {
            usize::MAX
        }
    }

    fn read(&mut self, c: char) {
        if matches!(self.state, State::Opened | State::Key(_) | State::Held(_)) {
            self.object.push(c);
        }
        match &mut self.state {
            State::Outside => self.open_on(c),
            State::Opened => match c {
                ' ' | '\t' | '\n' | '\r' => {}
                '"' => self.state = State::Key(String::new()),
                _ => {
                    self.state = State::Outside;
                    self.open_on(c);
                }
            },
            State::Key(key) => match c {
                '"' => {
                    let object = Object {
                        depth: 1,
                        in_string: false,
                        escaped: false,
                    };
                    self.state = if CALL_KEYS.contains(&key.as_str()) {
                        State::Held(object)
                    } else {
                        State::Shown(object)
                    };
                }
                // An escape can still spell a call key: the parser decides on the whole.
                '\\' => self.state = State::Held(Object::in_first_key(true)),
                _ => {
                    key.push(c);
                    if !CALL_KEYS.iter().any(|k| k.starts_with(key.as_str())) {
                        self.state = State::Shown(Object::in_first_key(false));
                    }
                }
            },
            State::Shown(object) => {
                if object.closes(c) {
                    self.state = State::Outside;
                }
            }
            State::Held(object) => {
                if object.closes(c) {
                    self.state = if extract_tool_calls_from_text(&self.object).is_empty() {
                        State::Outside
                    } else {
                        State::Blocked
                    };
                }
            }
            State::Blocked => {}
        }
    }

    fn open_on(&mut self, c: char) {
        if c == '{' {
            self.state = State::Opened;
            self.start = self.seen;
            self.object.clear();
            self.object.push(c);
        }
    }
}
