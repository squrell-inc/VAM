//! A small XML tree over quick-xml, enough for the Office parts `vam-doc` reads.

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

use crate::error::DocError;

#[derive(Debug, Default)]
pub struct El {
    /// Local name, without the namespace prefix.
    pub name: String,
    /// Attributes by qualified name (`r:id`, `val`).
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<Node>,
}

#[derive(Debug)]
pub enum Node {
    El(El),
    Text(String),
}

fn local(qname: &str) -> String {
    match qname.rsplit_once(':') {
        Some((_, l)) => l.to_string(),
        None => qname.to_string(),
    }
}

impl El {
    /// Attribute by local name, ignoring any prefix (`w:val` matches `val`).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name || k.rsplit_once(':').map(|(_, l)| l) == Some(name))
            .map(|(_, v)| v.as_str())
    }

    /// Attribute with a namespace prefix and this local name (`r:id`).
    pub fn prefixed_attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.rsplit_once(':').map(|(_, l)| l) == Some(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn children(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|k| match k {
            Node::El(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&El> {
        self.children().find(|e| e.name == name)
    }

    /// First descendant (depth first, self excluded) with this local name.
    pub fn find(&self, name: &str) -> Option<&El> {
        for c in self.children() {
            if c.name == name {
                return Some(c);
            }
            if let Some(f) = c.find(name) {
                return Some(f);
            }
        }
        None
    }

    /// Every descendant with this local name, in document order.
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a El>) {
        for c in self.children() {
            if c.name == name {
                out.push(c);
            } else {
                c.find_all(name, out);
            }
        }
    }

    /// All text below this element.
    pub fn text(&self) -> String {
        let mut s = String::new();
        self.collect_text(&mut s);
        s
    }

    fn collect_text(&self, s: &mut String) {
        for k in &self.kids {
            match k {
                Node::Text(t) => s.push_str(t),
                Node::El(e) => e.collect_text(s),
            }
        }
    }
}

fn entity(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => None,
    }
}

/// Parse a whole XML part into a tree under an unnamed root.
pub fn parse(data: &[u8]) -> Result<El, DocError> {
    let mut reader = Reader::from_reader(data);
    let mut stack: Vec<El> = vec![El::default()];
    let mut buf = Vec::new();
    let fail = |e: String| DocError::ParseFailed(format!("an XML part is damaged ({e})"));
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| fail(e.to_string()))?;
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let mut el = El {
                    name: local(e.name().as_ref()),
                    ..El::default()
                };
                for a in e.attributes().flatten() {
                    let key = a.key.as_ref().to_string();
                    let val = a
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    el.attrs.push((key, val));
                }
                if matches!(ev, Event::Start(_)) {
                    stack.push(el);
                } else if let Some(top) = stack.last_mut() {
                    top.kids.push(Node::El(el));
                }
            }
            Event::End(_) => {
                if stack.len() > 1 {
                    if let Some(done) = stack.pop() {
                        if let Some(top) = stack.last_mut() {
                            top.kids.push(Node::El(done));
                        }
                    }
                }
            }
            Event::Text(t) => {
                let s = t.xml10_content().into_owned();
                if let Some(top) = stack.last_mut() {
                    top.kids.push(Node::Text(s));
                }
            }
            Event::CData(t) => {
                let s = t.xml10_content().into_owned();
                if let Some(top) = stack.last_mut() {
                    top.kids.push(Node::Text(s));
                }
            }
            Event::GeneralRef(r) => {
                let c = match r.resolve_char_ref() {
                    Ok(Some(c)) => Some(c),
                    _ => entity(&r.xml10_content()),
                };
                if let (Some(c), Some(top)) = (c, stack.last_mut()) {
                    top.kids.push(Node::Text(c.to_string()));
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    while stack.len() > 1 {
        if let Some(done) = stack.pop() {
            if let Some(top) = stack.last_mut() {
                top.kids.push(Node::El(done));
            }
        }
    }
    stack
        .pop()
        .ok_or_else(|| fail("empty document".to_string()))
}
