//! The per-call egress envelope for connection bindings (CN-2.2, CN-2.3).
//!
//! A connector binding (`vamsec_m365_graph`) is a placeholder the guest sends and the host swaps
//! for the member's access token. The swap is allowed only inside the shape the calling tool
//! declared in its manifest: binding, exact host, method, and either a path prefix on a segment
//! boundary (reads) or an exact path (writes, CN-4.3: `/v1.0/me/events` does not admit
//! `/v1.0/me/events/x/forward`). Everything here is pure: no DNS, no vault, no token.
//! [`Envelope::screen`] decides before any secret work; the token source reads the token only
//! after the destination check and only for a [`ConnectionGrant`] it was handed.
//!
//! Path rules (open question 3): one percent-decode per segment, dot segments and `//` refused,
//! query and fragment ignored, case-sensitive, host exact (no port other than 443, no
//! subdomain, no trailing dot), https only, no userinfo. Both kinds of path go through the same
//! [`normalize_path`]; an exact path also refuses a trailing slash on the request. An exact path
//! may leave whole segments open (`{id}`, [`exact_admits`]).

use crate::skill_egress::{slot_takes, valid_exact_path, SLOT};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One shape a tool declared: what it may reach through a connector binding.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shape {
    pub binding: String,
    pub host: String,
    pub methods: Vec<String>,
    pub path_prefixes: Vec<String>,
    /// Exact paths: the request path must equal one of these (no trailing slash, nothing
    /// beneath), where an open slot `{id}` stands for one segment. Rows stored before this field existed read as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// A binding a connector definition offers: the placeholder the guest holds and the hosts the
/// definition pins it to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingSpec {
    /// The connector URN a skill names in `requiresConnector`.
    pub connector: String,
    pub name: String,
    pub placeholder: String,
    pub hosts: Vec<String>,
    pub place: KeyPlace,
}

/// The one place of a request where a binding's placeholder may stand. Read from the connector
/// file ([`KeyPlace::of`]), never from a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPlace {
    /// `Authorization`: the placeholder alone, or after `Bearer`.
    Bearer,
    /// The header that the binding names.
    Header(HeaderInject),
    /// `Authorization`: the placeholder alone, or after `Basic`.
    Basic,
    /// `Authorization`: the placeholder alone. The node signs the request.
    Signature,
}

impl KeyPlace {
    pub fn of(provider: &crate::connector::Provider, b: &crate::connector::Binding) -> Self {
        use crate::connector::Provider;
        match provider {
            Provider::Oauth2(_) | Provider::ApiKey(_) => {
                HeaderInject::of(b).map_or(Self::Bearer, Self::Header)
            }
            Provider::Basic(_) => Self::Basic,
            Provider::ClientCredentials(_) | Provider::GoogleServiceAccount(_) => Self::Bearer,
            Provider::Aws(_) => Self::Signature,
        }
    }

    /// The header that carries the placeholder.
    pub fn header_name(&self) -> &str {
        match self {
            Self::Header(h) => &h.name,
            _ => "Authorization",
        }
    }

    /// Whether `value` is the placeholder, alone or after what stands before it in this place.
    fn accepts(&self, value: &str, placeholder: &str) -> bool {
        let value = value.trim();
        if value == placeholder {
            return true;
        }
        let after_word = |word: &str| {
            value.split_once(' ').is_some_and(|(first, rest)| {
                first.eq_ignore_ascii_case(word) && rest.trim() == placeholder
            })
        };
        match self {
            Self::Bearer => after_word("Bearer"),
            Self::Basic => after_word("Basic"),
            Self::Header(h) => value == format!("{}{placeholder}", h.prefix),
            Self::Signature => false,
        }
    }
}

/// Where an `inject: header` binding puts its credential. Read from the connector file's binding
/// ([`HeaderInject::of`]), never from a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderInject {
    /// The header name as the file spells it (compared case-insensitively against a request's).
    pub name: String,
    /// Text put before the credential in the header value; empty for none.
    pub prefix: String,
}

impl HeaderInject {
    /// The header of a binding that injects into a named header; `None` for any other binding.
    pub fn of(b: &crate::connector::Binding) -> Option<Self> {
        match (b.inject, &b.header_name) {
            (crate::connector::Inject::Header, Some(name)) => Some(Self {
                name: name.clone(),
                prefix: b.prefix.clone().unwrap_or_default(),
            }),
            _ => None,
        }
    }
}

/// The host's record of the tool call that is running now.
#[derive(Debug, Clone)]
pub struct ActiveCall {
    pub call_id: String,
    pub tool: String,
    pub requires_connector: Option<String>,
    pub shapes: Vec<Shape>,
    /// The lifecycle generation of the lease the call was authorized under (the effect journal
    /// records the generation a write left from).
    pub generation: u64,
    /// The run the call belongs to, when the host knows it.
    pub run_id: Option<String>,
    deadline: Instant,
}

impl ActiveCall {
    pub fn new(
        call_id: impl Into<String>,
        tool: impl Into<String>,
        requires_connector: Option<String>,
        shapes: Vec<Shape>,
        ttl: Duration,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            tool: tool.into(),
            requires_connector,
            shapes,
            generation: 0,
            run_id: None,
            deadline: Instant::now() + ttl,
        }
    }

    /// Records the run the call belongs to.
    pub fn with_run(mut self, run_id: Option<String>) -> Self {
        self.run_id = run_id;
        self
    }

    /// Records the lease generation the call was authorized under.
    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }
}

/// One per session: the call the PEP last authorized (open question 1). Replaced by the next
/// intent, cleared at turn commit, at the next inference request, at session end, or when the
/// tool timeout plus a grace has passed.
#[derive(Debug, Default)]
pub struct CallWindow {
    slot: Mutex<Option<ActiveCall>>,
}

impl CallWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&self, call: ActiveCall) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(call);
    }

    pub fn clear(&self) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// The active call, if its deadline has not passed (an expired one is dropped).
    pub fn current(&self) -> Option<ActiveCall> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|c| Instant::now() >= c.deadline) {
            *slot = None;
        }
        slot.clone()
    }
}

/// What the gate shows the envelope: the effective request after URL-site substitution.
pub struct ConnectionRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a HashMap<String, String>,
    /// The header lines beyond the first of their name, which the map has no room for.
    pub repeated: &'a [(String, String)],
    pub body: &'a [u8],
}

/// A request the envelope admitted. `attach` must find the same call still active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionGrant {
    pub call_id: String,
    pub tool: String,
    pub connector: String,
    pub binding: String,
    pub host: String,
    /// The request's method, upper case.
    pub method: String,
    /// The lease generation of the active call.
    pub generation: u64,
    /// The run of the active call.
    pub run_id: Option<String>,
    /// The header that carries the placeholder, and then the credential. It leaves once.
    pub header: String,
}

/// A request method that cannot change anything at the far end. Every other method is a write
/// (the effect journal records it before it is sent).
pub fn is_read_method(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

/// A refusal: fixed text for the guest, and the rule for the `egress.decided` DENY event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionRefusal {
    pub text: String,
    pub rule: String,
}

impl std::fmt::Display for ConnectionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// The pure half of a token source: the binding table, the window, and every shape check.
#[derive(Debug)]
pub struct Envelope {
    bindings: Vec<BindingSpec>,
    window: std::sync::Arc<CallWindow>,
}

const HOST_PORT: &str = "443";

impl Envelope {
    pub fn new(bindings: Vec<BindingSpec>, window: std::sync::Arc<CallWindow>) -> Self {
        Self { bindings, window }
    }

    pub fn window(&self) -> &std::sync::Arc<CallWindow> {
        &self.window
    }

    /// True when `host` is pinned by any binding that has a placeholder (case-insensitive,
    /// trailing dot ignored; hosts are matched exactly, as `screen` does).
    pub fn binds_host(&self, host: &str) -> bool {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        self.bindings.iter().any(|b| {
            !b.placeholder.is_empty() && b.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host))
        })
    }

    pub fn binding(&self, connector: &str, name: &str) -> Option<&BindingSpec> {
        self.bindings
            .iter()
            .find(|b| b.connector == connector && b.name == name)
    }

    /// See the module docs. Order: method override, placeholder site, target form, window, tool declaration,
    /// binding and connector, host, method, path.
    pub fn screen(
        &self,
        req: &ConnectionRequest<'_>,
    ) -> Result<Option<ConnectionGrant>, ConnectionRefusal> {
        let present: Vec<&BindingSpec> = self
            .bindings
            .iter()
            .filter(|b| !b.placeholder.is_empty() && carries(req, &b.placeholder))
            .collect();
        let spec = match present.as_slice() {
            [] => return Ok(None),
            [one] => *one,
            _ => return Err(self.refuse_form(None, "more than one connection placeholder")),
        };

        let window = self.window.current();
        let tool = window.as_ref().map(|c| c.tool.as_str());

        if overrides_method(req) {
            return Err(self.refuse_form(tool, "a header that changes the method"));
        }

        if !placeholder_in_place(req, &spec.placeholder, &spec.place) {
            let name = match &spec.place {
                KeyPlace::Header(h) => format!("`{}`", h.name),
                _ => "Authorization".into(),
            };
            return Err(self.refuse_form(
                tool,
                &format!("the placeholder is only valid as the {name} value"),
            ));
        }
        let target = match Target::parse(req.url) {
            Ok(t) => t,
            Err(why) => return Err(self.refuse_form(tool, why)),
        };

        let Some(call) = window else {
            return Err(ConnectionRefusal {
                text: "Connection credential refused: no tool call is active, so this request is outside any declared shape.".into(),
                rule: "connection egress (no active tool call)".into(),
            });
        };
        let rule = format!("tool:{} egress", call.tool);
        let outside = || ConnectionRefusal {
            text: outside_text(&call),
            rule: rule.clone(),
        };
        if call.shapes.is_empty() || call.requires_connector.is_none() {
            return Err(ConnectionRefusal {
                text: fit(format!(
                    "Connection credential refused: tool '{}' declares no egress shape, so this request is outside its declared shape.",
                    call.tool
                )),
                rule: rule.clone(),
            });
        }
        if call.requires_connector.as_deref() != Some(spec.connector.as_str()) {
            return Err(outside());
        }
        let method = req.method.to_ascii_uppercase();
        let segments = match normalize_path(&target.path) {
            Ok(s) => s,
            Err(_) => return Err(outside()),
        };
        let host_pinned = spec.hosts.contains(&target.host);
        let admitted = host_pinned
            && call.shapes.iter().any(|s| {
                s.binding == spec.name
                    && s.host == target.host
                    && s.methods.contains(&method)
                    && (s.path_prefixes.iter().any(|p| prefix_admits(p, &segments))
                        || s.paths
                            .iter()
                            .any(|p| exact_admits(p, &target.path, &segments)))
            });
        if !admitted {
            return Err(outside());
        }
        Ok(Some(ConnectionGrant {
            call_id: call.call_id,
            tool: call.tool,
            connector: spec.connector.clone(),
            binding: spec.name.clone(),
            host: target.host,
            method,
            generation: call.generation,
            run_id: call.run_id,
            header: spec.place.header_name().to_string(),
        }))
    }

    /// No gap between `screen` and `attach`: the call the grant was made for must still be the
    /// active one.
    pub fn recheck(&self, grant: &ConnectionGrant) -> Result<(), ConnectionRefusal> {
        match self.window.current() {
            Some(c) if c.call_id == grant.call_id && c.tool == grant.tool => Ok(()),
            _ => Err(ConnectionRefusal {
                text: "Connection credential refused: the tool call ended, so this request is outside any declared shape.".into(),
                rule: format!("tool:{} egress", grant.tool),
            }),
        }
    }

    fn refuse_form(&self, tool: Option<&str>, why: &str) -> ConnectionRefusal {
        ConnectionRefusal {
            text: fit(format!(
                "Connection credential refused: outside the declared shape ({why})."
            )),
            rule: match tool {
                Some(t) => format!("tool:{t} egress"),
                None => "connection egress".into(),
            },
        }
    }
}

fn outside_text(call: &ActiveCall) -> String {
    let declared: Vec<String> = call
        .shapes
        .iter()
        .map(|s| {
            let reach: Vec<String> = s
                .path_prefixes
                .iter()
                .cloned()
                .chain(s.paths.iter().map(|p| format!("exactly {p}")))
                .collect();
            format!("{} {} {}", s.methods.join("/"), s.host, reach.join(","))
        })
        .collect();
    fit(format!(
        "Connection credential refused: this request is outside the declared shape of tool '{}' ({}).",
        call.tool,
        declared.join("; ")
    ))
}

/// Keeps a refusal on one short line (the port-55 reply cuts at 200 characters).
fn fit(mut s: String) -> String {
    s.retain(|c| !c.is_control());
    if s.len() > 190 {
        let mut end = 189;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

/// The prefix every installed connector's placeholder starts with (`vamsec_<connector id>_<name>`,
/// enforced at import).
pub const PLACEHOLDER_PREFIX: &str = "vamsec_";

/// Whether the request carries text that may be a connector placeholder (the prefix anywhere a
/// placeholder is looked for). As cheap as matching one more placeholder; used to tell a request
/// that may name a connector installed after the binding table was built from one that carries none.
pub fn may_carry_placeholder(req: &ConnectionRequest<'_>) -> bool {
    carries(req, PLACEHOLDER_PREFIX)
}

fn carries(req: &ConnectionRequest<'_>, placeholder: &str) -> bool {
    req.url.contains(placeholder)
        || req.headers.values().any(|v| v.contains(placeholder))
        || req.headers.keys().any(|k| k.contains(placeholder))
        || repeats(req, placeholder)
        || contains_bytes(req.body, placeholder.as_bytes())
}

/// The placeholder is in a header line beyond the first of its name.
fn repeats(req: &ConnectionRequest<'_>, placeholder: &str) -> bool {
    req.repeated
        .iter()
        .any(|(name, value)| name.contains(placeholder) || value.contains(placeholder))
}

fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Puts `<prefix><value>` in the one header `name`, after removing every letter case of that name
/// from `headers`, and touches no other header. Refused, with nothing changed, when `name` is not an
/// RFC 9110 header name or is one an injected key must never land in (`Host`, `Cookie`,
/// `Proxy-*`, the framing headers), or when `prefix` or `value` holds a control character.
/// The gate (`vam_network::connection::set_header`) and `vam connector test` both inject through this.
pub fn inject_header(
    headers: &mut HashMap<String, String>,
    name: &str,
    prefix: &str,
    value: &str,
) -> Result<(), ConnectionRefusal> {
    if crate::connector::check_header_name(name).is_err()
        || prefix.chars().any(char::is_control)
        || value.chars().any(char::is_control)
    {
        return Err(ConnectionRefusal {
            text: "Connection credential refused: this binding cannot be attached.".into(),
            rule: "connection egress (header)".into(),
        });
    }
    headers.retain(|k, _| !k.eq_ignore_ascii_case(name));
    headers.insert(name.to_string(), format!("{prefix}{value}"));
    Ok(())
}

/// The placeholder is in no URL, no body, no header name, no repeated line and no header but the
/// one of its place; that header has one line; and every header of that name in the map (any letter
/// case) is exactly the placeholder, alone or after what stands before it there.
fn placeholder_in_place(req: &ConnectionRequest<'_>, placeholder: &str, place: &KeyPlace) -> bool {
    if req.url.contains(placeholder)
        || contains_bytes(req.body, placeholder.as_bytes())
        || req.headers.keys().any(|k| k.contains(placeholder))
        || repeats(req, placeholder)
        || req
            .repeated
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(place.header_name()))
    {
        return false;
    }
    let mut seen = false;
    for (name, value) in req.headers {
        if name.eq_ignore_ascii_case(place.header_name()) {
            if !place.accepts(value, placeholder) {
                return false;
            }
            seen = true;
        } else if value.contains(placeholder) {
            return false;
        }
    }
    seen
}

/// Headers that ask the far end to act on another method than the one that was checked.
const METHOD_OVERRIDES: [&str; 3] = [
    "x-http-method-override",
    "x-http-method",
    "x-method-override",
];

fn overrides_method(req: &ConnectionRequest<'_>) -> bool {
    let repeated = req.repeated.iter().map(|(name, _)| name);
    req.headers.keys().chain(repeated).any(|name| {
        METHOD_OVERRIDES
            .iter()
            .any(|o| name.trim().eq_ignore_ascii_case(o))
    })
}

/// The parts of a request URL the envelope trusts, read from the raw string (the `url` crate
/// folds `..` and `%2e%2e` before anyone can see them).
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub path: String,
}

impl Target {
    pub fn parse(url: &str) -> Result<Self, &'static str> {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("HTTPS://"))
            .ok_or("https only")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        if authority.contains('@') {
            return Err("no credentials in the URL");
        }
        let host = match authority.rsplit_once(':') {
            Some((h, port)) if port == HOST_PORT && !h.contains(':') => h,
            Some(_) => return Err("host port not allowed"),
            None => authority,
        };
        if host.is_empty() || host.ends_with('.') || host.starts_with('[') {
            return Err("host form not allowed");
        }
        let host = host.to_ascii_lowercase();
        let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
        let path = if path_end == 0 {
            "/"
        } else {
            &tail[..path_end]
        };
        // What the gate will dispatch must be what was checked.
        let parsed = url::Url::parse(url).map_err(|_| "unparsable URL")?;
        if parsed.host_str() != Some(host.as_str()) || parsed.path() != path {
            return Err("URL is not in canonical form");
        }
        Ok(Self {
            host,
            path: path.to_string(),
        })
    }
}

/// Splits a request path into decoded segments, or says why it is refused. A single trailing
/// empty segment (a trailing slash) is dropped.
pub fn normalize_path(raw: &str) -> Result<Vec<String>, &'static str> {
    if !raw.starts_with('/') {
        return Err("path must start with /");
    }
    if raw
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b >= 0x80)
    {
        return Err("control, space, backslash or non-ASCII byte");
    }
    let mut parts: Vec<&str> = raw[1..].split('/').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts == [""] {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() {
            return Err("empty segment");
        }
        let decoded = percent_decode_once(part).ok_or("bad percent escape")?;
        if decoded == "." || decoded == ".." {
            return Err("dot segment");
        }
        if decoded.contains('/') || decoded.contains('\\') || decoded.contains('%') {
            return Err("encoded slash or double encoding");
        }
        if decoded.chars().any(|c| c.is_control()) {
            return Err("control character");
        }
        out.push(decoded);
    }
    Ok(out)
}

fn percent_decode_once(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3)?;
            let hi = (hex[0] as char).to_digit(16)?;
            let lo = (hex[1] as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A declared prefix admits a path when its segments are the leading segments of the path
/// (`/v1.0/me/messages` admits `/v1.0/me/messages/abc`, not `/v1.0/me/messagesX`). A trailing
/// slash on the prefix is ignored; `/` admits the whole host.
pub fn prefix_admits(prefix: &str, segments: &[String]) -> bool {
    let mut p: Vec<&str> = prefix.trim_start_matches('/').split('/').collect();
    while p.last() == Some(&"") {
        p.pop();
    }
    p.len() <= segments.len() && p.iter().zip(segments).all(|(a, b)| *a == b.as_str())
}

/// A declared exact path admits a request only when the request path names the same segments and
/// does not end in a slash. `raw_path` is the request path before decoding (query already cut off):
/// [`normalize_path`] drops one trailing slash, so `/events/` would otherwise equal `/events`.
/// `segments` are the once-decoded segments from [`normalize_path`], so the dot-segment,
/// encoded-slash and double-encoding refusals have already applied. A declared path that is not in
/// the form publish accepts (root, trailing slash, empty or dot segment) admits nothing.
///
/// A declared `{id}` segment takes any one segment that [`slot_takes`]; every other segment must
/// be equal, and so must the number of segments. A declared path with a brace is held to the whole
/// publish rule first, so a stored path whose slots break it admits nothing.
pub fn exact_admits(exact: &str, raw_path: &str, segments: &[String]) -> bool {
    if exact.contains(['{', '}']) && !valid_exact_path(exact) {
        return false;
    }
    if !exact.starts_with('/') || exact.len() < 2 || exact.ends_with('/') || raw_path.ends_with('/')
    {
        return false;
    }
    let want: Vec<&str> = exact[1..].split('/').collect();
    if want.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return false;
    }
    want.len() == segments.len()
        && want.iter().zip(segments).all(|(a, b)| {
            if *a == SLOT {
                slot_takes(b)
            } else {
                *a == b.as_str()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const PH: &str = "vamsec_m365_graph";
    const URN: &str = "urn:vam:connector:hub.squrell.cloud/squrell/microsoft-365";

    fn shape(methods: &[&str], prefix: &str) -> Shape {
        Shape {
            binding: "graph".into(),
            host: "graph.microsoft.com".into(),
            methods: methods.iter().map(|m| m.to_string()).collect(),
            path_prefixes: vec![prefix.into()],
            paths: vec![],
        }
    }

    fn exact_shape(methods: &[&str], path: &str) -> Shape {
        Shape {
            path_prefixes: vec![],
            paths: vec![path.into()],
            ..shape(methods, "/")
        }
    }

    fn envelope(call: Option<ActiveCall>) -> Envelope {
        let window = Arc::new(CallWindow::new());
        if let Some(c) = call {
            window.open(c);
        }
        Envelope::new(
            vec![BindingSpec {
                connector: URN.into(),
                name: "graph".into(),
                placeholder: PH.into(),
                hosts: vec!["graph.microsoft.com".into()],
                place: KeyPlace::Bearer,
            }],
            window,
        )
    }

    fn read_call() -> ActiveCall {
        ActiveCall::new(
            "c1",
            "m365_probe_search",
            Some(URN.into()),
            vec![shape(&["GET"], "/v1.0/me/messages")],
            Duration::from_secs(60),
        )
    }

    fn headers(auth: &str) -> HashMap<String, String> {
        HashMap::from([("Authorization".to_string(), auth.to_string())])
    }

    fn screen(
        e: &Envelope,
        method: &str,
        url: &str,
        h: &HashMap<String, String>,
        body: &[u8],
    ) -> Result<Option<ConnectionGrant>, ConnectionRefusal> {
        e.screen(&ConnectionRequest {
            method,
            url,
            repeated: &[],
            headers: h,
            body,
        })
    }

    fn get(e: &Envelope, url: &str) -> Result<Option<ConnectionGrant>, ConnectionRefusal> {
        screen(e, "GET", url, &headers(PH), b"")
    }

    #[track_caller]
    fn refused(r: Result<Option<ConnectionGrant>, ConnectionRefusal>) -> ConnectionRefusal {
        let r = r.expect_err("must be refused");
        assert!(r.text.contains("declared shape"), "{}", r.text);
        assert!(r.text.len() <= 200, "{}", r.text.len());
        assert!(!r.text.contains(PH));
        r
    }

    #[test]
    fn a_method_override_is_refused() {
        let e = envelope(Some(read_call()));
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        for name in [
            "X-HTTP-Method-Override",
            "x-http-method-override",
            "X-HTTP-METHOD-OVERRIDE",
            "X-HTTP-Method",
            "x-http-method",
            "X-Method-Override",
            "x-method-override",
        ] {
            // The same method as the request's own is refused too.
            for value in ["DELETE", "GET", ""] {
                let mut h = headers(PH);
                h.insert(name.into(), value.into());
                let r = refused(screen(&e, "GET", url, &h, b""));
                assert!(r.text.contains("changes the method"), "{name}: {}", r.text);
                assert_eq!(r.rule, "tool:m365_probe_search egress");
                // Without a placeholder it is not a connection request.
                h.remove("Authorization");
                assert_eq!(screen(&e, "GET", url, &h, b""), Ok(None), "{name}");
            }
            let repeated = [(name.to_string(), "DELETE".to_string())];
            refused(e.screen(&ConnectionRequest {
                method: "GET",
                url,
                repeated: &repeated,
                headers: &headers(PH),
                body: b"",
            }));
        }
        // A name that only looks like one is a plain header.
        let mut h = headers(PH);
        h.insert("X-HTTP-Method-Overrides".into(), "DELETE".into());
        assert!(screen(&e, "GET", url, &h, b"").unwrap().is_some());
    }

    #[test]
    fn the_declared_read_is_admitted() {
        let e = envelope(Some(read_call()));
        for url in [
            "https://graph.microsoft.com/v1.0/me/messages",
            "https://graph.microsoft.com/v1.0/me/messages?$top=5",
            "https://graph.microsoft.com/v1.0/me/messages#frag",
            "https://graph.microsoft.com/v1.0/me/messages/",
            "https://graph.microsoft.com/v1.0/me/messages/AAMk%3D",
            "https://graph.microsoft.com/v1.0/me/%6Dessages",
            "https://graph.microsoft.com:443/v1.0/me/messages",
            "https://GRAPH.microsoft.com/v1.0/me/messages",
        ] {
            let g = get(&e, url).unwrap_or_else(|r| panic!("{url}: {}", r.text));
            let g = g.expect("grant");
            assert_eq!(g.binding, "graph");
            assert_eq!(g.host, "graph.microsoft.com");
            assert_eq!(g.tool, "m365_probe_search");
        }
        // Bearer form and lowercase header name are the same placeholder.
        let h = HashMap::from([("authorization".to_string(), format!("bearer {PH}"))]);
        assert!(screen(
            &e,
            "get",
            "https://graph.microsoft.com/v1.0/me/messages",
            &h,
            b""
        )
        .unwrap()
        .is_some());
    }

    #[test]
    fn only_a_request_carrying_the_placeholder_prefix_may_name_an_unknown_connector() {
        let req = |h: &HashMap<String, String>, url: &'static str, body: &'static [u8]| {
            may_carry_placeholder(&ConnectionRequest {
                method: "GET",
                url,
                repeated: &[],
                headers: h,
                body,
            })
        };
        let plain = headers("Bearer real-token");
        assert!(!req(&plain, "https://api.example.com/x", b"{}"));
        assert!(req(
            &headers("Bearer vamsec_new_api"),
            "https://api.example.com/x",
            b""
        ));
        assert!(req(
            &plain,
            "https://api.example.com/x?t=vamsec_new_api",
            b""
        ));
        assert!(req(&plain, "https://api.example.com/x", b"vamsec_new_api"));
    }

    #[test]
    fn requests_without_a_connection_placeholder_take_the_static_path() {
        let e = envelope(None);
        let h = headers("Bearer vamsec_other");
        assert_eq!(
            screen(&e, "GET", "https://example.com/x", &h, b"").unwrap(),
            None
        );
    }

    #[test]
    fn path_tricks_are_refused() {
        let e = envelope(Some(read_call()));
        for path in [
            "/v1.0/me/messagesX",
            "/v1.0/me/messages/../sendMail",
            "/v1.0/me/messages/%2e%2e/sendMail",
            "/v1.0/me/messages/%2E%2E/sendMail",
            "/v1.0/me/messages/%2e/x",
            "/v1.0/me/messages/./x",
            "/v1.0/me//messages",
            "/v1.0/me/messages//x",
            "/v1.0/me/messages%2FsendMail",
            "/v1.0/me/messages/%2Fx",
            "/v1.0/me/messages/%252e%252e/x",
            "/v1.0/me/messages/%5cx",
            "/v1.0/me/messages/x%00",
            "/v1.0/me/messages/%zz",
            "/V1.0/me/messages",
            "/v1.0/me/messages;a=1",
            "/v1.0/users",
            "/v1.0/me",
            "/",
            "//graph.microsoft.com/v1.0/me/messages",
        ] {
            let url = format!("https://graph.microsoft.com{path}");
            refused(get(&e, &url));
        }
        refused(get(&e, "https://graph.microsoft.com/v1.0/me/messages/a b"));
        refused(get(&e, "https://graph.microsoft.com/v1.0/me/messages/a\tb"));
        refused(get(&e, "https://graph.microsoft.com/v1.0/me/messages/a\\b"));
        refused(get(&e, "https://graph.microsoft.com/v1.0/me/messages/é"));
    }

    #[test]
    fn host_and_scheme_must_be_exact() {
        let e = envelope(Some(read_call()));
        for url in [
            "https://graph.microsoft.com:8443/v1.0/me/messages",
            "https://graph.microsoft.com./v1.0/me/messages",
            "https://sub.graph.microsoft.com/v1.0/me/messages",
            "https://graph.microsoft.com.evil.com/v1.0/me/messages",
            "https://user@graph.microsoft.com/v1.0/me/messages",
            "https://graph.microsoft.com@evil.com/v1.0/me/messages",
            "https://evil.com/v1.0/me/messages",
            "http://graph.microsoft.com/v1.0/me/messages",
            "https://127.0.0.1/v1.0/me/messages",
            "https://[::1]/v1.0/me/messages",
            "graph.microsoft.com/v1.0/me/messages",
        ] {
            refused(get(&e, url));
        }
    }

    #[test]
    fn method_must_be_declared() {
        let e = envelope(Some(read_call()));
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        for m in [
            "POST", "post", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "TRACE", "CONNECT",
        ] {
            refused(screen(&e, m, url, &headers(PH), b""));
        }
    }

    #[test]
    fn a_read_tool_cannot_reach_send_mail() {
        let e = envelope(Some(read_call()));
        refused(screen(
            &e,
            "POST",
            "https://graph.microsoft.com/v1.0/me/sendMail",
            &headers(PH),
            b"{}",
        ));
        refused(get(&e, "https://graph.microsoft.com/v1.0/users"));
    }

    #[test]
    fn a_send_tool_window_admits_its_post_only() {
        let call = ActiveCall::new(
            "c2",
            "m365_probe_send",
            Some(URN.into()),
            vec![shape(&["POST"], "/v1.0/me/sendMail")],
            Duration::from_secs(60),
        );
        let e = envelope(Some(call));
        let url = "https://graph.microsoft.com/v1.0/me/sendMail";
        assert!(screen(&e, "POST", url, &headers(PH), b"{}")
            .unwrap()
            .is_some());
        refused(screen(&e, "GET", url, &headers(PH), b""));
        refused(get(&e, "https://graph.microsoft.com/v1.0/me/messages"));
    }

    fn exact_call(method: &str, path: &str) -> Envelope {
        envelope(Some(ActiveCall::new(
            "c9",
            "m365_create_event",
            Some(URN.into()),
            vec![exact_shape(&[method], path)],
            Duration::from_secs(60),
        )))
    }

    #[test]
    fn an_exact_path_admits_that_path_only() {
        let e = exact_call("POST", "/v1.0/me/events");
        let post = |url: &str| screen(&e, "POST", url, &headers(PH), b"{}");
        for url in [
            "https://graph.microsoft.com/v1.0/me/events",
            "https://graph.microsoft.com/v1.0/me/events?x=1",
            "https://graph.microsoft.com/v1.0/me/events#frag",
            "https://graph.microsoft.com:443/v1.0/me/events",
            "https://graph.microsoft.com/v1.0/me/%65vents",
        ] {
            let g = post(url).unwrap_or_else(|r| panic!("{url}: {}", r.text));
            assert_eq!(g.expect("grant").tool, "m365_create_event");
        }
        // Everything the create could otherwise reach by prefix.
        for url in [
            "https://graph.microsoft.com/v1.0/me/events/x/forward",
            "https://graph.microsoft.com/v1.0/me/events/x/cancel",
            "https://graph.microsoft.com/v1.0/me/events/x/decline",
            "https://graph.microsoft.com/v1.0/me/events/x",
            "https://graph.microsoft.com/v1.0/me/events/",
            "https://graph.microsoft.com/v1.0/me/events/?x=1",
            "https://graph.microsoft.com/v1.0/me/events//",
            "https://graph.microsoft.com/v1.0/me/events%2F",
            "https://graph.microsoft.com/v1.0/me/events%2Fx%2Fforward",
            "https://graph.microsoft.com/v1.0/me/events/%2E%2E/sendMail",
            "https://graph.microsoft.com/v1.0/me/events/../sendMail",
            "https://graph.microsoft.com/v1.0/me/events/./",
            "https://graph.microsoft.com/v1.0/me/%2565vents",
            "https://graph.microsoft.com/v1.0/me/eventsX",
            "https://graph.microsoft.com/v1.0/me/Events",
            "https://graph.microsoft.com/v1.0/me",
            "https://graph.microsoft.com/v1.0/me/sendMail",
            "https://graph.microsoft.com/v1.0/me/messages/x/send",
            "https://graph.microsoft.com/",
            "https://graph.microsoft.com",
        ] {
            refused(post(url));
        }
        // The method still has to be declared.
        refused(screen(
            &e,
            "GET",
            "https://graph.microsoft.com/v1.0/me/events",
            &headers(PH),
            b"",
        ));
        refused(screen(
            &e,
            "DELETE",
            "https://graph.microsoft.com/v1.0/me/events",
            &headers(PH),
            b"",
        ));
    }

    #[test]
    fn a_draft_create_cannot_send_the_draft() {
        let e = exact_call("POST", "/v1.0/me/messages");
        let post = |url: &str| screen(&e, "POST", url, &headers(PH), b"");
        assert!(post("https://graph.microsoft.com/v1.0/me/messages")
            .unwrap()
            .is_some());
        for url in [
            "https://graph.microsoft.com/v1.0/me/messages/AAMk/send",
            "https://graph.microsoft.com/v1.0/me/messages/AAMk/forward",
            "https://graph.microsoft.com/v1.0/me/messages/AAMk/createForward",
            "https://graph.microsoft.com/v1.0/me/sendMail",
        ] {
            let r = refused(post(url));
            assert!(r.text.contains("exactly /v1.0/me/messages"), "{}", r.text);
        }
    }

    #[test]
    fn prefixes_and_exact_paths_in_one_shape_and_in_several() {
        let mut both = shape(&["POST"], "/v1.0/me/messages");
        both.paths = vec!["/v1.0/me/sendMail".into()];
        let e = envelope(Some(ActiveCall::new(
            "c8",
            "t",
            Some(URN.into()),
            vec![both, exact_shape(&["PATCH"], "/v1.0/me/events")],
            Duration::from_secs(60),
        )));
        let ok = |m: &str, p: &str| {
            screen(
                &e,
                m,
                &format!("https://graph.microsoft.com{p}"),
                &headers(PH),
                b"",
            )
            .is_ok()
        };
        assert!(ok("POST", "/v1.0/me/messages/x/send"));
        assert!(ok("POST", "/v1.0/me/sendMail"));
        assert!(!ok("POST", "/v1.0/me/sendMail/x"));
        assert!(ok("PATCH", "/v1.0/me/events"));
        assert!(!ok("PATCH", "/v1.0/me/events/x"));
        assert!(!ok("PATCH", "/v1.0/me/sendMail"));
        assert!(!ok("POST", "/v1.0/me/events"));
    }

    #[test]
    fn a_shape_stored_before_exact_paths_still_reads() {
        let old = r#"{"binding":"graph","host":"graph.microsoft.com","methods":["GET"],"path_prefixes":["/v1.0/me/messages"]}"#;
        let s: Shape = serde_json::from_str(old).unwrap();
        assert!(s.paths.is_empty());
        let back = serde_json::to_string(&s).unwrap();
        assert!(!back.contains("paths\""), "{back}");
    }

    #[test]
    fn exact_rules() {
        let segs = |p: &str| normalize_path(p).unwrap();
        assert!(exact_admits("/a/b", "/a/b", &segs("/a/b")));
        assert!(!exact_admits("/a/b", "/a/b/", &segs("/a/b/")));
        assert!(!exact_admits("/a/b", "/a", &segs("/a")));
        assert!(!exact_admits("/a/b", "/a/b/c", &segs("/a/b/c")));
        // A declared path that publish would refuse admits nothing, even a request equal to it.
        assert!(!exact_admits("/", "/", &segs("/")));
        assert!(!exact_admits("", "/", &segs("/")));
        assert!(!exact_admits("/a/b/", "/a/b", &segs("/a/b")));
        assert!(!exact_admits("/a//b", "/a/b", &segs("/a/b")));
        assert!(!exact_admits("/a/../b", "/b", &segs("/b")));
        assert!(!exact_admits("a/b", "/a/b", &segs("/a/b")));
    }

    const SLOTTED: [&str; 3] = [
        "/v1.0/chats/{id}/messages",
        "/v1.0/teams/{id}/channels/{id}/messages",
        "/v1.0/teams/{id}/channels/{id}/messages/{id}/replies",
    ];

    /// Whether a tool that declared `paths` may POST to `request` (path and query).
    fn admits(paths: &[&str], request: &str) -> bool {
        let mut shape = exact_shape(&["POST"], "/");
        shape.paths = paths.iter().map(|p| p.to_string()).collect();
        let e = envelope(Some(ActiveCall::new(
            "c9",
            "t",
            Some(URN.into()),
            vec![shape],
            Duration::from_secs(60),
        )));
        let url = format!("https://graph.microsoft.com{request}");
        match screen(&e, "POST", &url, &headers(PH), b"") {
            Ok(grant) => {
                assert!(grant.is_some(), "{request}");
                // What is sent upstream is what was judged.
                let sent = url::Url::parse(&url).unwrap();
                assert!(request.starts_with(sent.path()), "{request}: {sent}");
                true
            }
            Err(refusal) => {
                assert!(refusal.text.contains("declared shape"), "{}", refusal.text);
                false
            }
        }
    }

    /// The address `declared` with `ids` in its slots, in order.
    fn filled(declared: &str, ids: &[&str]) -> String {
        let mut ids = ids.iter();
        let parts: Vec<&str> = declared
            .split('/')
            .map(|p| if p == SLOT { ids.next().unwrap() } else { p })
            .collect();
        parts.join("/")
    }

    /// TM-R11: every row of the spec's table, for each slot.
    #[test]
    fn a_slot_takes_exactly_one_part() {
        const REAL: &str = "19:abc@thread.v2";
        let longest = "a".repeat(512);
        let longest_encoded = "%61".repeat(512);
        let good = [
            REAL,
            "19%3Aabc%40thread.v2",
            "a",
            "7",
            "AbZ09-_.~:@=",
            "a%2eb",
            longest.as_str(),
            longest_encoded.as_str(),
        ];
        let too_long = "a".repeat(513);
        let bad = [
            "",
            "a%2Fb",
            "a%2fmembers",
            "a%5Cb",
            "a\\b",
            "a%252Fb",
            "a%2541",
            "a%3Fb",
            "a%23b",
            "a%00",
            "a$b",
            "a%24b",
            ".",
            "..",
            "%2e",
            "%2E%2e",
            ".%2e",
            ".a",
            "-a",
            ":a",
            "%3Aabc",
            "=",
            "a%20b",
            "a b",
            "a+b",
            "a;b",
            "a,b",
            "a'b",
            "a(1)",
            "a*",
            "a!",
            "a&b",
            "a|b",
            "a{b",
            "%7Bid%7D",
            "{id}",
            "caf%C3%A9",
            "a%ff",
            "a%4",
            too_long.as_str(),
        ];
        for declared in SLOTTED {
            let slots = declared.split('/').filter(|p| *p == SLOT).count();
            for slot in 0..slots {
                let with = |part: &str| {
                    let mut ids = vec![REAL; slots];
                    ids[slot] = part;
                    filled(declared, &ids)
                };
                for part in good {
                    assert!(admits(&[declared], &with(part)), "{declared} {slot} {part}");
                }
                for part in bad {
                    assert!(
                        !admits(&[declared], &with(part)),
                        "{declared} {slot} {part:?}"
                    );
                }
            }

            let whole = filled(declared, &vec![REAL; slots]);
            assert!(admits(&[declared], &format!("{whole}?$top=5")), "{whole}");
            assert!(admits(&[declared], &format!("{whole}#x")), "{whole}");
            // Nothing beside it: one part more, one fewer, another fixed part, a trailing slash.
            let (above, last) = whole.rsplit_once('/').unwrap();
            for other in [
                format!("{whole}/"),
                format!("{whole}/1"),
                above.to_string(),
                format!("{above}/members"),
                format!("{above}/{REAL}/{last}"),
                format!("{above}//{last}"),
                format!("/{whole}"),
                whole.replace("/v1.0/", "/beta/"),
                whole.replace("/messages", "/Messages"),
            ] {
                assert!(!admits(&[declared], &other), "{declared} {other}");
            }
        }
        for other in [
            "/v1.0/chats/19:abc/members",
            "/v1.0/chats/a/b/messages",
            "/v1.0/chats/19:abc/messages/1",
            "/v1.0/chats/messages",
            "/v1.0/chats//messages",
            "/v1.0/chats/19:abc/messages/",
        ] {
            assert!(!admits(&SLOTTED, other), "{other}");
        }
    }

    /// TM-R12: whatever a stored row holds.
    #[test]
    fn a_bad_stored_slot_admits_nothing() {
        for (stored, request) in [
            ("/{id}/messages", "/me/messages"),
            ("/v1.0/me/{id}", "/v1.0/me/sendMail"),
            ("/v1.0/me/{id}", "/v1.0/me/%7Bid%7D"),
            ("/a/{id}/{id}/{id}/{id}/b", "/a/1/2/3/4/b"),
            (
                "/v1.0/chats/a{id}/messages",
                "/v1.0/chats/a%7Bid%7D/messages",
            ),
            (
                "/v1.0/chats/{chat}/messages",
                "/v1.0/chats/%7Bchat%7D/messages",
            ),
            ("/v1.0/chats/{id}/{x}", "/v1.0/chats/1/%7Bx%7D"),
            ("/v1.0/chats/{id}/messages?x", "/v1.0/chats/1/messages"),
        ] {
            let segments = normalize_path(request).unwrap();
            assert!(!exact_admits(stored, request, &segments), "{stored}");
            assert!(!admits(&[stored], request), "{stored} {request}");
        }
        // A bad entry takes nothing from the good one beside it.
        assert!(admits(
            &["/v1.0/me/{id}", SLOTTED[0]],
            "/v1.0/chats/1/messages"
        ));
    }

    #[test]
    fn no_window_undeclared_tool_and_other_skill_are_refused() {
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        refused(get(&envelope(None), url));

        let bare = ActiveCall::new(
            "c3",
            "m365_probe_undeclared",
            Some(URN.into()),
            vec![],
            Duration::from_secs(60),
        );
        let r = refused(get(&envelope(Some(bare)), url));
        assert!(r.text.contains("m365_probe_undeclared"));
        assert_eq!(r.rule, "tool:m365_probe_undeclared egress");

        let no_connector = ActiveCall::new(
            "c4",
            "t",
            None,
            vec![shape(&["GET"], "/")],
            Duration::from_secs(60),
        );
        refused(get(&envelope(Some(no_connector)), url));

        let other_urn = ActiveCall::new(
            "c5",
            "t",
            Some("urn:vam:connector:evil.example/x/microsoft-365".into()),
            vec![shape(&["GET"], "/")],
            Duration::from_secs(60),
        );
        refused(get(&envelope(Some(other_urn)), url));

        let mut other_binding = read_call();
        other_binding.shapes[0].binding = "other".into();
        refused(get(&envelope(Some(other_binding)), url));

        let mut other_host = read_call();
        other_host.shapes[0].host = "evil.example".into();
        refused(get(&envelope(Some(other_host)), url));
    }

    #[test]
    fn an_expired_or_cleared_window_admits_nothing() {
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        let expired = ActiveCall::new(
            "c",
            "t",
            Some(URN.into()),
            vec![shape(&["GET"], "/")],
            Duration::ZERO,
        );
        refused(get(&envelope(Some(expired)), url));

        let e = envelope(Some(read_call()));
        assert!(get(&e, url).unwrap().is_some());
        e.window().clear();
        refused(get(&e, url));
    }

    #[test]
    fn the_placeholder_is_only_valid_as_the_authorization_value() {
        let e = envelope(Some(read_call()));
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        // In the URL, the body, another header, a header name.
        refused(get(&e, &format!("{url}?token={PH}")));
        refused(screen(&e, "GET", url, &headers(PH), PH.as_bytes()));
        let mut h = headers(PH);
        h.insert("X-Echo".into(), PH.into());
        refused(screen(&e, "GET", url, &h, b""));
        let mut h = headers(PH);
        h.insert(PH.into(), "1".into());
        refused(screen(&e, "GET", url, &h, b""));
        // Not exactly the placeholder.
        for v in [
            format!("Basic {PH}"),
            format!("Bearer {PH}x"),
            format!("Bearer {PH} extra"),
            format!("{PH}{PH}"),
            format!("x {PH}"),
        ] {
            refused(screen(&e, "GET", url, &headers(&v), b""));
        }
        // A second Authorization spelling that is not the placeholder.
        let mut h = headers(PH);
        h.insert("authorization".into(), "Bearer evil".into());
        refused(screen(&e, "GET", url, &h, b""));
        // The placeholder somewhere but no Authorization header at all.
        let h = HashMap::from([("X-Echo".to_string(), PH.to_string())]);
        refused(screen(&e, "GET", url, &h, b""));
    }

    #[test]
    fn refusals_name_the_tool_and_never_echo_the_request() {
        let e = envelope(Some(read_call()));
        let r = refused(screen(
            &e,
            "POST",
            "https://graph.microsoft.com/v1.0/me/sendMail",
            &headers(PH),
            b"",
        ));
        assert!(r.text.contains("m365_probe_search"));
        assert!(!r.text.contains("sendMail"));
        assert_eq!(r.rule, "tool:m365_probe_search egress");
    }

    #[test]
    fn recheck_requires_the_same_active_call() {
        let e = envelope(Some(read_call()));
        let grant = get(&e, "https://graph.microsoft.com/v1.0/me/messages")
            .unwrap()
            .unwrap();
        assert!(e.recheck(&grant).is_ok());
        // The next intent replaced the call between authorize and attach.
        e.window().open(ActiveCall::new(
            "c-next",
            "other",
            None,
            vec![],
            Duration::from_secs(60),
        ));
        assert!(e.recheck(&grant).is_err());
        e.window().clear();
        assert!(e.recheck(&grant).is_err());
    }

    #[test]
    fn prefix_rules() {
        let segs = |p: &str| normalize_path(p).unwrap();
        assert!(prefix_admits("/", &segs("/anything/at/all")));
        assert!(prefix_admits("/a/b/", &segs("/a/b")));
        assert!(prefix_admits("/a/b", &segs("/a/b/")));
        assert!(!prefix_admits("/a/b", &segs("/a")));
        assert!(!prefix_admits("/a/b", &segs("/a/bc")));
    }

    // ---- a binding that injects into a named header --------------------------------------------

    const KPH: &str = "vamsec_notesdesk_api";
    const KURN: &str = "urn:vam:connector:connectors.community.example/community/notesdesk";

    fn key_shape() -> Shape {
        Shape {
            binding: "api".into(),
            host: "api.notesdesk.example".into(),
            methods: vec!["GET".into()],
            path_prefixes: vec!["/v1/notes".into()],
            paths: vec![],
        }
    }

    fn key_envelope(place: KeyPlace) -> Envelope {
        let window = Arc::new(CallWindow::new());
        window.open(ActiveCall::new(
            "c1",
            "note_search",
            Some(KURN.into()),
            vec![key_shape()],
            Duration::from_secs(60),
        ));
        Envelope::new(
            vec![BindingSpec {
                connector: KURN.into(),
                name: "api".into(),
                placeholder: KPH.into(),
                hosts: vec!["api.notesdesk.example".into()],
                place,
            }],
            window,
        )
    }

    fn named(name: &str, prefix: &str) -> KeyPlace {
        KeyPlace::Header(HeaderInject {
            name: name.into(),
            prefix: prefix.into(),
        })
    }

    const KURL: &str = "https://api.notesdesk.example/v1/notes";

    fn pairs(h: &[(&str, &str)]) -> HashMap<String, String> {
        h.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[track_caller]
    fn refused_site(e: &Envelope, url: &str, h: &HashMap<String, String>, body: &[u8], site: &str) {
        let r = screen(e, "GET", url, h, body).expect_err("must be refused");
        assert!(r.text.contains("declared shape"), "{}", r.text);
        assert!(r.text.contains(site), "{}: {site}", r.text);
        assert!(r.text.len() <= 200, "{}", r.text.len());
        assert!(!r.text.contains(KPH), "{}", r.text);
    }

    #[test]
    fn a_header_binding_takes_the_placeholder_as_the_whole_value_of_its_header() {
        let e = key_envelope(named("X-Api-Key", ""));
        for h in [
            pairs(&[("X-Api-Key", KPH)]),
            pairs(&[("x-api-key", KPH)]),
            pairs(&[("X-API-KEY", KPH)]),
            pairs(&[("X-Api-Key", &format!("  {KPH} "))]),
            // Two spellings of the header, both exactly the placeholder.
            pairs(&[("X-Api-Key", KPH), ("x-api-key", KPH)]),
            pairs(&[("X-Api-Key", KPH), ("Accept", "application/json")]),
        ] {
            let g =
                screen(&e, "GET", KURL, &h, b"").unwrap_or_else(|r| panic!("{h:?}: {}", r.text));
            assert_eq!(g.unwrap().binding, "api");
        }
        // With a declared prefix the header is the placeholder after the prefix, or bare.
        let e = key_envelope(named("X-Token", "Token "));
        for v in [format!("Token {KPH}"), KPH.to_string()] {
            let h = pairs(&[("X-Token", &v)]);
            assert!(screen(&e, "GET", KURL, &h, b"").unwrap().is_some(), "{v}");
        }
        for v in [
            format!("Bearer {KPH}"),
            format!("Token {KPH} extra"),
            format!("token {KPH}"),
            format!("Token  {KPH}"),
            format!("{KPH}{KPH}"),
            format!("x{KPH}"),
        ] {
            let h = pairs(&[("X-Token", &v)]);
            refused_site(&e, KURL, &h, b"", "only valid as the `X-Token` value");
        }
    }

    #[test]
    fn a_header_binding_refuses_the_placeholder_anywhere_else() {
        let e = key_envelope(named("X-Api-Key", ""));
        let site = "only valid as the `X-Api-Key` value";
        let good = pairs(&[("X-Api-Key", KPH)]);
        // In the URL (path, query, fragment), in the body.
        for url in [
            format!("{KURL}?key={KPH}"),
            format!("{KURL}/{KPH}"),
            format!("{KURL}#{KPH}"),
        ] {
            refused_site(&e, &url, &good, b"", site);
        }
        refused_site(&e, KURL, &good, KPH.as_bytes(), site);
        refused_site(
            &e,
            KURL,
            &good,
            format!("{{\"key\":\"{KPH}\"}}").as_bytes(),
            site,
        );
        // In another header, in Authorization (the bearer's site), in a header name, and in the
        // named header's own value together with other text.
        for h in [
            pairs(&[("X-Api-Key", KPH), ("X-Echo", KPH)]),
            pairs(&[("X-Api-Key", KPH), ("Authorization", KPH)]),
            pairs(&[
                ("X-Api-Key", KPH),
                ("Authorization", &format!("Bearer {KPH}")),
            ]),
            pairs(&[("X-Api-Key", KPH), (KPH, "1")]),
            pairs(&[("Authorization", KPH)]),
            pairs(&[("X-Other-Key", KPH)]),
            pairs(&[("X-Api-Key-2", KPH)]),
            pairs(&[("X-Api-Key", &format!("{KPH},{KPH}"))]),
            pairs(&[("X-Api-Key", &format!("a {KPH}"))]),
            // Two spellings, one of them not the placeholder: the guest cannot smuggle its own
            // value into the header the key goes in.
            pairs(&[("X-Api-Key", KPH), ("x-api-key", "other")]),
            pairs(&[("X-Api-Key", KPH), ("x-api-key", &format!("Bearer {KPH}"))]),
        ] {
            refused_site(&e, KURL, &h, b"", site);
        }
        // The named header is required: no header, no admission (and no key to attach).
        refused_site(&e, KURL, &pairs(&[("Accept", "*/*")]), KPH.as_bytes(), site);
        // Another binding's placeholder or none at all takes the static path, as before.
        let other = pairs(&[("X-Api-Key", "vamsec_other_api")]);
        assert_eq!(screen(&e, "GET", KURL, &other, b"").unwrap(), None);
    }

    #[test]
    fn a_bearer_binding_is_unchanged_and_never_takes_a_named_header() {
        let e = key_envelope(KeyPlace::Bearer);
        let bearer = pairs(&[("Authorization", &format!("Bearer {KPH}"))]);
        assert!(screen(&e, "GET", KURL, &bearer, b"").unwrap().is_some());
        // The same words as ever.
        let r = screen(&e, "GET", KURL, &pairs(&[("X-Api-Key", KPH)]), b"").unwrap_err();
        assert!(
            r.text
                .contains("the placeholder is only valid as the Authorization value"),
            "{}",
            r.text
        );
        let r = screen(
            &e,
            "GET",
            KURL,
            &pairs(&[("Authorization", KPH), ("X-Api-Key", KPH)]),
            b"",
        )
        .unwrap_err();
        assert!(r.text.contains("Authorization value"), "{}", r.text);
    }

    #[test]
    fn a_header_binding_still_needs_the_shape_the_host_and_the_call() {
        let e = key_envelope(named("X-Api-Key", ""));
        let h = pairs(&[("X-Api-Key", KPH)]);
        for url in [
            "https://api.notesdesk.example/v1/admin/export",
            "https://eu.api.notesdesk.example/v1/notes",
            "https://api.notesdesk.example.evil.example/v1/notes",
            "http://api.notesdesk.example/v1/notes",
        ] {
            let r = screen(&e, "GET", url, &h, b"").unwrap_err();
            assert!(r.text.contains("declared shape"), "{url}: {}", r.text);
        }
        assert!(screen(&e, "POST", KURL, &h, b"").is_err());
        e.window().clear();
        let r = screen(&e, "GET", KURL, &h, b"").unwrap_err();
        assert!(r.text.contains("no tool call is active"), "{}", r.text);
    }

    #[test]
    fn the_header_inject_of_a_binding_comes_only_from_the_file() {
        let file = |extra: serde_json::Value| {
            let mut v = serde_json::json!({
                "name": "api", "placeholder": KPH, "value": "api_key",
                "inject": "bearer", "hosts": ["api.notesdesk.example"]
            });
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            serde_json::from_value::<crate::connector::Binding>(v).unwrap()
        };
        let place = |b: &crate::connector::Binding| {
            let provider = serde_json::json!({ "kind": "api_key", "fields": [] });
            KeyPlace::of(&serde_json::from_value(provider).unwrap(), b)
        };
        assert_eq!(place(&file(serde_json::json!({}))), KeyPlace::Bearer);
        assert_eq!(
            place(&file(
                serde_json::json!({ "inject": "header", "headerName": "X-Api-Key" })
            )),
            named("X-Api-Key", "")
        );
        assert_eq!(
            place(&file(serde_json::json!({
                "inject": "header", "headerName": "X-Token", "prefix": "Token "
            }))),
            named("X-Token", "Token ")
        );
        // A header name on a bearer binding is ignored here (the file validator refuses it).
        assert_eq!(
            place(&file(serde_json::json!({ "headerName": "X-Api-Key" }))),
            KeyPlace::Bearer
        );
    }

    #[test]
    fn the_kind_decides_the_words_before_the_placeholder() {
        let taken = |place: KeyPlace, value: &str| {
            let e = key_envelope(place);
            screen(&e, "GET", KURL, &pairs(&[("Authorization", value)]), b"").is_ok()
        };
        for (place, word) in [
            (KeyPlace::Bearer, "Bearer"),
            (KeyPlace::Basic, "Basic"),
            (KeyPlace::Signature, ""),
        ] {
            assert!(taken(place.clone(), KPH), "{place:?} alone");
            for other in ["Bearer", "Basic", "AWS4-HMAC-SHA256"] {
                let line = format!("{other} {KPH}");
                assert_eq!(taken(place.clone(), &line), other == word, "{line}");
            }
        }
    }

    /// KT-R408: the service's own word in `Authorization`.
    #[test]
    fn a_key_in_authorization_with_its_own_word() {
        for (prefix, taken) in [
            ("Token ", vec![KPH.to_string(), format!("Token {KPH}")]),
            ("", vec![KPH.to_string()]),
        ] {
            crate::connector::check_header_name("Authorization").unwrap();
            let e = key_envelope(named("Authorization", prefix));
            for line in taken {
                let h = pairs(&[("authorization", &line)]);
                assert!(screen(&e, "GET", KURL, &h, b"").unwrap().is_some());
            }
            for h in [
                pairs(&[("Authorization", &format!("Bearer {KPH}"))]),
                pairs(&[("X-Api-Key", KPH)]),
                pairs(&[("Authorization", KPH), ("X-Api-Key", KPH)]),
            ] {
                refused_site(&e, KURL, &h, b"", "only valid as the `Authorization` value");
            }
            let mut headers = pairs(&[("authorization", KPH), ("X-Keep", "1")]);
            inject_header(&mut headers, "Authorization", prefix, "KEY").unwrap();
            assert_eq!(headers["Authorization"], format!("{prefix}KEY"));
            assert_eq!(headers.len(), 2);
        }
        let mut headers = HashMap::new();
        assert!(inject_header(&mut headers, "Cookie", "", "KEY").is_err());
    }

    #[test]
    fn a_placeholder_in_a_repeated_header_line_is_refused() {
        for place in [KeyPlace::Bearer, KeyPlace::Basic, named("X-Api-Key", "")] {
            let name = place.header_name().to_string();
            let e = key_envelope(place);
            for (headers, repeated) in [
                (pairs(&[(&name, KPH)]), vec![(name.clone(), KPH.into())]),
                (pairs(&[(&name, "other")]), vec![(name.clone(), KPH.into())]),
                (
                    pairs(&[(&name, KPH)]),
                    vec![("x-other".to_string(), format!("a {KPH}"))],
                ),
            ] {
                let request = ConnectionRequest {
                    method: "GET",
                    url: KURL,
                    headers: &headers,
                    repeated: &repeated,
                    body: b"",
                };
                e.screen(&request).expect_err("must be refused");
            }
        }
    }
}
