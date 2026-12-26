//! Which part of a reply may be shown while it is written: JSON that may be a tool call written
//! as text waits.
//!
//! Only outermost objects are judged: `{`, optional whitespace, `"`. Any other brace is prose,
//! and so is an object from the character on that no JSON can have there: like the parser, the
//! gate then looks again from the byte after its brace, so prose such as `{"` hides no call.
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

/// What may come next inside an object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// A key, or the end of the object when it is still empty.
    KeyOrEnd,
    Key,
    Colon,
    Value,
    /// A value, or the end of the array when it is still empty.
    ValueOrEnd,
    CommaOrEnd,
}

/// The token being read.
enum Token {
    None,
    Text {
        key: bool,
        escaped: bool,
    },
    Number,
    /// What is left of `true`, `false` or `null`.
    Word(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
enum Read {
    More,
    Complete,
    /// No JSON object goes on like this.
    NotJson,
}

/// The shared parser reads no JSON nested deeper than this.
const MAX_DEPTH: usize = 128;

/// Follows one JSON object character by character, from after its `{`. It lets a few malformed
/// numbers and escapes through; the parser judges the complete object.
struct Json {
    /// The open objects (`true`) and arrays, the innermost last.
    open: Vec<bool>,
    next: Next,
    token: Token,
}

impl Json {
    fn after_brace() -> Self {
        Self {
            open: vec![true],
            next: Next::KeyOrEnd,
            token: Token::None,
        }
    }

    fn read(&mut self, c: char) -> Read {
        match &mut self.token {
            Token::Text { escaped, .. } if *escaped => {
                *escaped = false;
                return Read::More;
            }
            Token::Text { key, escaped } => {
                match c {
                    '\\' => *escaped = true,
                    '"' => {
                        self.next = if *key { Next::Colon } else { Next::CommaOrEnd };
                        self.token = Token::None;
                    }
                    c if c < ' ' => return Read::NotJson,
                    _ => {}
                }
                return Read::More;
            }
            Token::Word(rest) => {
                let Some(rest) = rest.strip_prefix(c) else {
                    return Read::NotJson;
                };
                self.token = if rest.is_empty() {
                    Token::None
                } else {
                    Token::Word(rest)
                };
                return Read::More;
            }
            Token::Number if matches!(c, '0'..='9' | '.' | 'e' | 'E' | '+' | '-') => {
                return Read::More;
            }
            Token::Number => self.token = Token::None,
            Token::None => {}
        }
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            return Read::More;
        }
        let in_object = self.open.last() == Some(&true);
        match (self.next, c) {
            (Next::KeyOrEnd | Next::Key, '"') => {
                self.token = Token::Text {
                    key: true,
                    escaped: false,
                }
            }
            (Next::Colon, ':') => self.next = Next::Value,
            (Next::CommaOrEnd, ',') => {
                self.next = if in_object { Next::Key } else { Next::Value };
            }
            (Next::KeyOrEnd, '}') => return self.close(),
            (Next::CommaOrEnd, '}') if in_object => return self.close(),
            (Next::ValueOrEnd, ']') => return self.close(),
            (Next::CommaOrEnd, ']') if !in_object => return self.close(),
            (Next::Value | Next::ValueOrEnd, _) => return self.value(c),
            _ => return Read::NotJson,
        }
        Read::More
    }

    fn value(&mut self, c: char) -> Read {
        self.next = Next::CommaOrEnd;
        match c {
            '{' | '[' => {
                if self.open.len() == MAX_DEPTH {
                    return Read::NotJson;
                }
                self.open.push(c == '{');
                self.next = if c == '{' {
                    Next::KeyOrEnd
                } else {
                    Next::ValueOrEnd
                };
            }
            '"' => {
                self.token = Token::Text {
                    key: false,
                    escaped: false,
                }
            }
            '-' | '0'..='9' => self.token = Token::Number,
            't' => self.token = Token::Word("rue"),
            'f' => self.token = Token::Word("alse"),
            'n' => self.token = Token::Word("ull"),
            _ => return Read::NotJson,
        }
        Read::More
    }

    fn close(&mut self) -> Read {
        self.open.pop();
        self.next = Next::CommaOrEnd;
        if self.open.is_empty() {
            Read::Complete
        } else {
            Read::More
        }
    }
}

/// Whether an object waits.
enum Judged {
    /// Its first key, so far, can still become one of a call.
    Key(String),
    /// It does not start like a call: it is shown as it is written.
    Shown,
    /// It starts like a call and waits to be complete.
    Held,
}

enum State {
    /// In prose.
    Outside,
    /// After `{` and whitespace only.
    Opened,
    Object(Json, Judged),
    /// A call was read: nothing more is shown before the reply ends.
    Blocked,
}

pub(crate) struct JsonGate {
    state: State,
    /// Bytes of the reply read.
    seen: usize,
    /// Where the object that is being read starts.
    start: usize,
    /// That object's text so far.
    object: String,
    /// The names of the tools sent with the request, as the log reads the reply (TU-R332).
    sent_tools: Vec<String>,
}

impl Default for JsonGate {
    fn default() -> Self {
        Self {
            state: State::Outside,
            seen: 0,
            start: 0,
            object: String::new(),
            sent_tools: Vec::new(),
        }
    }
}

impl JsonGate {
    pub(crate) fn new(sent_tools: Vec<String>) -> Self {
        Self {
            sent_tools,
            ..Self::default()
        }
    }

    /// Reads the next piece of the reply.
    pub(crate) fn push(&mut self, piece: &str) {
        let mut again: Vec<char> = Vec::new();
        for c in piece.chars() {
            again.push(c);
            while let Some(c) = again.pop() {
                let goes_on = self.read(c);
                self.seen += c.len_utf8();
                if !goes_on {
                    // Not JSON after all: read on from the character after its brace.
                    let object = std::mem::take(&mut self.object);
                    self.state = State::Outside;
                    self.seen = self.start + 1;
                    again.extend(object[1..].chars().rev());
                }
            }
        }
    }

    fn holding(&self) -> bool {
        match self.state {
            State::Outside | State::Object(_, Judged::Shown) => false,
            State::Opened | State::Object(..) | State::Blocked => true,
        }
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
    /// tool calls from the reply's text: then a call that waits is never shown. Anything else
    /// that waits is.
    pub(crate) fn final_limit(&self, calls_read_from_text: bool) -> usize {
        let call_waits = match self.state {
            State::Blocked => true,
            // Cut off: the parser can still find a call inside it.
            _ => {
                self.holding()
                    && !extract_tool_calls_from_text(&self.object, &self.sent_tools).is_empty()
            }
        };
        if calls_read_from_text && call_waits {
            self.start
        } else {
            usize::MAX
        }
    }

    /// False when the object being read turned out to be no JSON.
    fn read(&mut self, c: char) -> bool {
        if !matches!(self.state, State::Outside | State::Blocked) {
            self.object.push(c);
        }
        match &mut self.state {
            State::Outside => self.open_on(c),
            State::Opened => match c {
                ' ' | '\t' | '\n' | '\r' => {}
                '"' => {
                    let mut json = Json::after_brace();
                    json.read(c);
                    self.state = State::Object(json, Judged::Key(String::new()));
                }
                _ => {
                    self.state = State::Outside;
                    self.open_on(c);
                }
            },
            State::Object(json, judged) => {
                let read = json.read(c);
                if let Judged::Key(key) = judged {
                    match c {
                        '"' if CALL_KEYS.contains(&key.as_str()) => *judged = Judged::Held,
                        '"' => *judged = Judged::Shown,
                        // An escape can still spell a call key: the parser decides on the whole.
                        '\\' => *judged = Judged::Held,
                        _ => {
                            key.push(c);
                            if !CALL_KEYS.iter().any(|k| k.starts_with(key.as_str())) {
                                *judged = Judged::Shown;
                            }
                        }
                    }
                }
                match read {
                    Read::More => {}
                    Read::NotJson => return false,
                    Read::Complete => {
                        let call = matches!(judged, Judged::Held)
                            && !extract_tool_calls_from_text(&self.object, &self.sent_tools)
                                .is_empty();
                        self.state = if call { State::Blocked } else { State::Outside };
                    }
                }
            }
            State::Blocked => {}
        }
        true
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
