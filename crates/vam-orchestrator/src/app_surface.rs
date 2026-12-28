//! App switches (design `app-switches.md`, spec AS1): what a shared App's runs may do.
//!
//! A record is a fixed set of switches. A preset (`answer`, `assistant`, `agent`) only fills them
//! in; the preset name is kept as a label. Switches can only take power away: AS2 turns them into
//! forbids in the App's gate. This module parses, validates and canonicalises a record; it has no
//! effect on runs by itself.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The default for a shared App with nothing set (A3).
pub const DEFAULT_PRESET: &str = "answer";
/// Presets, in order.
pub const PRESETS: &[&str] = &["answer", "assistant", "agent"];
/// Every switch, in canonical order (after `preset`).
pub const SWITCHES: &[&str] = &[
    "ask_user",
    "ask_person",
    "approvals",
    "delegate",
    "make",
    "memory",
    "tools",
    "show",
];
/// Show values, in canonical order.
pub const SHOW_VALUES: &[&str] = &["markdown", "cards", "asks", "pages"];
/// Switches on the later list: refused as not built (AS-R8).
pub const LATER_SWITCHES: &[&str] = &["web", "schedules", "fix_cards", "background"];
/// Show values on the later list.
pub const LATER_SHOW: &[&str] = &["streaming", "files", "progress"];
/// Most tool names in a list.
pub const MAX_TOOLS: usize = 64;
/// Longest tool name.
pub const MAX_TOOL_NAME: usize = 128;

/// The `tools` switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tools {
    All,
    ReadOnly,
    Named(Vec<String>),
}

/// One full record of switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    pub preset: String,
    pub ask_user: bool,
    pub ask_person: bool,
    /// `true` for `deny`, `false` for `owner`.
    pub approvals_deny: bool,
    pub delegate: bool,
    pub make: bool,
    /// `true` for `read`, `false` for `off`.
    pub memory_read: bool,
    /// `memory: read_write`: `remember` is not forbidden, and the memory broker's own rules
    /// decide each save (a shared App's broker rules are off unless an admin turns them on).
    pub memory_write: bool,
    pub tools: Tools,
    /// Subset of [`SHOW_VALUES`], in canonical order.
    pub show: Vec<String>,
}

fn show(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

impl Surface {
    /// The switches a preset fills in (design §3). `None` for an unknown name.
    pub fn preset(name: &str) -> Option<Self> {
        let s = match name {
            "answer" => Self::answer(),
            "assistant" => Surface {
                preset: name.into(),
                ask_user: true,
                ask_person: false,
                approvals_deny: false,
                delegate: false,
                make: true,
                memory_read: true,
                memory_write: false,
                tools: Tools::All,
                show: show(&["markdown", "cards", "asks"]),
            },
            "agent" => Surface {
                preset: name.into(),
                ask_user: true,
                ask_person: true,
                approvals_deny: false,
                delegate: true,
                make: true,
                memory_read: true,
                memory_write: false,
                tools: Tools::All,
                show: show(&["markdown", "cards", "asks"]),
            },
            _ => return None,
        };
        Some(s)
    }

    /// The default record (A3): the answer preset.
    pub fn default_record() -> Self {
        Self::answer()
    }

    fn answer() -> Self {
        Surface {
            preset: DEFAULT_PRESET.into(),
            ask_user: false,
            ask_person: false,
            approvals_deny: true,
            delegate: false,
            make: false,
            memory_read: false,
            memory_write: false,
            tools: Tools::ReadOnly,
            show: show(&["markdown"]),
        }
    }

    /// Applies a PUT body over `current` (AS-R6 to AS-R9): a named preset replaces the start
    /// point, then each switch given is set. The error names the switch.
    pub fn apply_put(current: &Surface, body: &Value) -> Result<Surface, String> {
        let obj = body
            .as_object()
            .ok_or_else(|| "the body must be a JSON object".to_string())?;
        for key in obj.keys() {
            check_key(key)?;
        }
        let mut s = match obj.get("preset") {
            None => current.clone(),
            Some(Value::String(name)) => Self::preset(name).ok_or_else(|| {
                format!("preset '{name}' is unknown (known: answer, assistant, agent)")
            })?,
            Some(_) => return Err("preset must be a string".into()),
        };
        for (key, value) in obj {
            if key != "preset" {
                s.set(key, value)?;
            }
        }
        if s.show.iter().any(|v| v == "pages") {
            return Err("a shared App can't show pages yet".into());
        }
        Ok(s)
    }

    fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        match key {
            "ask_user" => self.ask_user = as_bool(key, value)?,
            "ask_person" => self.ask_person = as_bool(key, value)?,
            "delegate" => self.delegate = as_bool(key, value)?,
            "make" => self.make = as_bool(key, value)?,
            "approvals" => {
                self.approvals_deny = match value.as_str() {
                    Some("deny") => true,
                    Some("owner") => false,
                    _ => return Err("switch 'approvals' must be \"owner\" or \"deny\"".into()),
                }
            }
            "memory" => {
                (self.memory_read, self.memory_write) = match value.as_str() {
                    Some("read_write") => (true, true),
                    Some("read") => (true, false),
                    Some("off") => (false, false),
                    _ => {
                        return Err(
                            "switch 'memory' must be \"off\", \"read\" or \"read_write\"".into(),
                        )
                    }
                }
            }
            "tools" => self.tools = parse_tools(value)?,
            "show" => self.show = parse_show(value)?,
            other => return Err(format!("switch '{other}' is unknown")),
        }
        Ok(())
    }

    /// The canonical JSON: `preset` first, then the switches in [`SWITCHES`] order (AS-R2).
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("preset".into(), Value::String(self.preset.clone()));
        m.insert("ask_user".into(), Value::Bool(self.ask_user));
        m.insert("ask_person".into(), Value::Bool(self.ask_person));
        m.insert(
            "approvals".into(),
            Value::String(if self.approvals_deny { "deny" } else { "owner" }.into()),
        );
        m.insert("delegate".into(), Value::Bool(self.delegate));
        m.insert("make".into(), Value::Bool(self.make));
        m.insert(
            "memory".into(),
            Value::String(
                match (self.memory_read, self.memory_write) {
                    (_, true) => "read_write",
                    (true, false) => "read",
                    _ => "off",
                }
                .into(),
            ),
        );
        m.insert(
            "tools".into(),
            match &self.tools {
                Tools::All => Value::String("all".into()),
                Tools::ReadOnly => Value::String("read_only".into()),
                Tools::Named(names) => {
                    Value::Array(names.iter().cloned().map(Value::String).collect())
                }
            },
        );
        m.insert(
            "show".into(),
            Value::Array(self.show.iter().cloned().map(Value::String).collect()),
        );
        Value::Object(m)
    }

    /// The canonical text (serde_json keeps insertion order with `preserve_order`; the keys are
    /// written in a fixed order either way by [`Self::canonical_text`]).
    pub fn canonical_text(&self) -> String {
        let v = self.to_json();
        let mut out = String::from("{");
        let mut first = true;
        for key in std::iter::once("preset").chain(SWITCHES.iter().copied()) {
            if !first {
                out.push(',');
            }
            first = false;
            out.push_str(&format!("\"{key}\":{}", v[key]));
        }
        out.push('}');
        out
    }

    /// `sha256:<hex>` of [`Self::canonical_text`].
    pub fn digest(&self) -> String {
        let hash = Sha256::digest(self.canonical_text().as_bytes());
        format!(
            "sha256:{}",
            hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
        )
    }

    /// Reads a stored record back. Strict: every switch present and valid (AS-R14).
    pub fn from_stored(text: &str) -> Result<Surface, String> {
        let v: Value =
            serde_json::from_str(text).map_err(|e| format!("stored switches do not parse: {e}"))?;
        let obj = v
            .as_object()
            .ok_or_else(|| "stored switches are not an object".to_string())?;
        let preset = obj
            .get("preset")
            .and_then(Value::as_str)
            .filter(|p| PRESETS.contains(p))
            .ok_or_else(|| "stored switches have no valid preset".to_string())?;
        let mut s = Self::preset(preset)
            .ok_or_else(|| "stored switches have no valid preset".to_string())?;
        for key in SWITCHES {
            let value = obj
                .get(*key)
                .ok_or_else(|| format!("stored switches miss '{key}'"))?;
            s.set(key, value)?;
        }
        if obj.len() != SWITCHES.len() + 1 {
            return Err("stored switches have an unknown key".into());
        }
        Ok(s)
    }

    /// Tool names of a `tools` list, empty for `all` and `read_only`.
    pub fn named_tools(&self) -> &[String] {
        match &self.tools {
            Tools::Named(n) => n,
            _ => &[],
        }
    }
}

fn check_key(key: &str) -> Result<(), String> {
    if key == "preset" || SWITCHES.contains(&key) {
        return Ok(());
    }
    if LATER_SWITCHES.contains(&key) {
        return Err(format!("switch '{key}' is not built on this version"));
    }
    Err(format!("switch '{key}' is unknown"))
}

fn as_bool(key: &str, value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("switch '{key}' must be true or false"))
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_TOOL_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}

fn parse_tools(value: &Value) -> Result<Tools, String> {
    match value {
        Value::String(s) if s == "all" => Ok(Tools::All),
        Value::String(s) if s == "read_only" => Ok(Tools::ReadOnly),
        Value::Array(items) => {
            if items.is_empty() || items.len() > MAX_TOOLS {
                return Err(format!(
                    "switch 'tools' must list 1 to {MAX_TOOLS} tool names"
                ));
            }
            let mut names: Vec<String> = Vec::new();
            for item in items {
                let name = item
                    .as_str()
                    .filter(|n| valid_tool_name(n))
                    .ok_or_else(|| {
                        "switch 'tools' has a bad tool name (1 to 128 of A-Z a-z 0-9 . _ : / -)"
                            .to_string()
                    })?;
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
            Ok(Tools::Named(names))
        }
        _ => Err("switch 'tools' must be \"all\", \"read_only\" or a list of tool names".into()),
    }
}

fn parse_show(value: &Value) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "switch 'show' must be a list".to_string())?;
    let mut given: Vec<&str> = Vec::new();
    for item in items {
        let v = item
            .as_str()
            .ok_or_else(|| "switch 'show' must list strings".to_string())?;
        if LATER_SHOW.contains(&v) {
            return Err(format!("show '{v}' is not built on this version"));
        }
        if !SHOW_VALUES.contains(&v) {
            return Err(format!(
                "show '{v}' is unknown (known: markdown, cards, asks, pages)"
            ));
        }
        given.push(v);
    }
    Ok(SHOW_VALUES
        .iter()
        .filter(|v| given.contains(v))
        .map(|v| v.to_string())
        .collect())
}

/// The run-input key of the caller's narrowing and of the stamped host record (spec AS2).
pub const INPUT_KEY: &str = "surface";
/// The host-only run input with the model's note (AS-R30).
pub const NOTE_FIELD: &str = "surface_note";
/// Longest note, in bytes.
/// Tools forbids per generated gate (32 x ~250 bytes stays far below the 16 KiB ceiling).
const TOOLS_PER_GATE: usize = 32;

pub const NOTE_MAX_BYTES: usize = 600;
/// Why a switch is off, in the App switches answer (HH-R44).
pub const OFF_SET: &str = "set off in this App";
/// Why `ask_user` is off when the record has it on but the show list has no `asks`.
pub const OFF_NO_ASKS: &str = "the App's show list has no asks";
/// Why `make` is off: a shared App can't show pages (AS-R9).
pub const OFF_PAGES: &str = "a shared App can't show pages yet";
/// Reason text of a denial of `page_publish` or `try_app` by `make` (HH-R45, UA-R42).
pub const MAKE_DENIAL: &str = "a shared App can't show pages yet; answer in text";
/// The note line on a shared App's own connections (HH-R46).
pub const CONNECTIONS_NOTE: &str = "This App uses its own connections, not its owner's. If a tool you need is not in your list, say that this App has no connection for it.";
/// Reason text of a denial by a switch; `{switch}` is the switch's name.
pub const SWITCH_DENIAL: &str = "app switch '{switch}' is off in this App";
/// Reason text of a denial by `approvals: deny`; `{tool}` is the tool's name.
pub const APPROVALS_DENIAL: &str =
    "This App does not take approvals, so {tool} can't run here. Say what you would have done.";
/// Tools the host or the guest provides; `tools` never forbids them (AS-R25).
pub const OWN_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "delete_file",
    "glob",
    "grep",
    "run",
    "todo_write",
    "load_skill",
    "post_message",
    "show",
    "ask_user",
    "task_complete",
    "memory",
    "delegate_run",
    "background_start",
    "ask_person",
    "page_publish",
    "try_app",
    "notifications_list",
    "start_playbook",
    "step_complete",
    "run_step",
    "check_playbook_finish",
    "request_reply",
    "request_decline",
    "propose_change",
    "choose_route",
    "note_gap",
    "read_threads",
    "use_app",
    "pin_app",
    "open_thread",
];
/// The read-only side-effect class of a catalog entry (`SIDE_EFFECT_CLASS_READ_ONLY`).
const SIDE_EFFECT_READ_ONLY: i32 = 1;

/// Whether a tool name can be written between quotes in a generated forbid. The session's gate
/// builder refuses a catalog that holds a name this rejects (TC-R5), so nothing is skipped.
pub fn policy_safe_name(name: &str) -> bool {
    !name.contains('"') && !name.contains('\\')
}

fn tools_rank(t: &Tools) -> u8 {
    match t {
        Tools::All => 0,
        Tools::ReadOnly => 1,
        Tools::Named(_) => 2,
    }
}

impl Surface {
    /// Narrows these (the App's) switches by a run's `inputs.surface` object (AS-R18, AS-R19).
    /// Returns the result and whether anything changed. A wider value is an error naming it.
    pub fn narrow(&self, req: &Value) -> Result<(Surface, bool), String> {
        let obj = req
            .as_object()
            .ok_or_else(|| "inputs.surface must be an object".to_string())?;
        let wider = |k: &str| format!("surface.{k} can only narrow the App's setting");
        let mut s = self.clone();
        for (key, value) in obj {
            if key == "preset" || !SWITCHES.contains(&key.as_str()) {
                if LATER_SWITCHES.contains(&key.as_str()) {
                    return Err(format!("switch '{key}' is not built on this version"));
                }
                return Err(format!("inputs.surface: switch '{key}' is unknown"));
            }
            let mut next = s.clone();
            next.set(key, value)?;
            let ok = match key.as_str() {
                "ask_user" => !next.ask_user || s.ask_user,
                "ask_person" => !next.ask_person || s.ask_person,
                "delegate" => !next.delegate || s.delegate,
                "make" => !next.make || s.make,
                "approvals" => next.approvals_deny || !s.approvals_deny,
                "memory" => {
                    let level = |x: &Surface| u8::from(x.memory_read) + u8::from(x.memory_write);
                    level(&next) <= level(&s)
                }
                "show" => next.show.iter().all(|v| s.show.contains(v)),
                "tools" => match (&s.tools, &next.tools) {
                    (Tools::Named(have), Tools::Named(want)) => {
                        want.iter().all(|w| have.contains(w))
                    }
                    // A named list is checked by name only, so from `read_only` it could name a
                    // tool that changes things: refused as a widening.
                    (Tools::ReadOnly, Tools::Named(_)) => false,
                    (have, want) => tools_rank(want) >= tools_rank(have),
                },
                _ => false,
            };
            if !ok {
                return Err(wider(key));
            }
            s = next;
        }
        let changed = s != *self;
        Ok((s, changed))
    }

    /// What the client can show turns switches off (AS-R22): no `asks` means no `ask_user`; no
    /// `cards` and no `pages` means no `make`. (No `cards` also forbids `show`, at enforcement.)
    pub fn apply_show(&mut self) {
        let has = |v: &str| self.show.iter().any(|s| s == v);
        if !has("asks") {
            self.ask_user = false;
        }
        // Pages are refused on shared Apps (AS-R9), so `make` ends up off there (AS-R22).
        if !has("pages") {
            self.make = false;
        }
    }

    /// The switches a run of this App gets before any run narrowing: this record after the
    /// show rules of AS-R22 (HH-R43).
    pub fn effective(&self) -> Surface {
        let mut s = self.clone();
        s.apply_show();
        s
    }

    /// Each switch that is off for this record's runs, with a plain reason (HH-R44):
    /// `[{switch, reason}]` in switch order.
    pub fn off_reasons(&self) -> Vec<Value> {
        let eff = self.effective();
        let mut out = Vec::new();
        let mut push = |switch: &str, reason: &str| {
            out.push(serde_json::json!({"switch": switch, "reason": reason}));
        };
        if !eff.ask_user {
            push(
                "ask_user",
                if self.ask_user { OFF_NO_ASKS } else { OFF_SET },
            );
        }
        if !eff.ask_person {
            push("ask_person", OFF_SET);
        }
        if !eff.delegate {
            push("delegate", OFF_SET);
        }
        if !eff.make {
            push("make", OFF_PAGES);
        }
        if !eff.memory_read && !eff.memory_write {
            push("memory", OFF_SET);
        }
        out
    }

    fn shows(&self, v: &str) -> bool {
        self.show.iter().any(|s| s == v)
    }

    /// The host record stamped on the run (AS-R16): `{preset, digest, switches, narrowed}`.
    pub fn record(&self, narrowed: bool) -> Value {
        serde_json::json!({
            "preset": self.preset,
            "digest": self.digest(),
            "switches": self.to_json(),
            "narrowed": narrowed,
        })
    }

    /// Reads a stamped host record back (session start, receipt).
    pub fn from_record(record: &Value) -> Result<(Surface, bool), String> {
        let switches = record
            .get("switches")
            .ok_or_else(|| "the stamped switches are missing".to_string())?;
        let s = Self::from_stored(&switches.to_string())?;
        Ok((
            s,
            record.get("narrowed").and_then(Value::as_bool) == Some(true),
        ))
    }

    /// The forbid groups for a session (AS-R24, AS-R25): `(reason, policy text)` pairs, each text
    /// a set of `forbid (principal in App::"<id>", ...)` statements. `catalog` is the session's
    /// tools with their side-effect class.
    pub fn forbids(&self, app_id: &str, catalog: &[(String, i32)]) -> Vec<(String, String)> {
        let tool = |name: &str| {
            format!(
                "forbid (principal in App::\"{app_id}\", action == Action::\"ExecuteTool\", resource == Tool::\"{name}\");\n"
            )
        };
        let reason = |switch: &str| {
            if switch == "make" {
                MAKE_DENIAL.to_string()
            } else {
                SWITCH_DENIAL.replace("{switch}", switch)
            }
        };
        let mut out = Vec::new();
        for (switch, on, name) in [
            ("ask_user", self.ask_user, "ask_user"),
            ("ask_person", self.ask_person, "ask_person"),
            ("delegate", self.delegate, "delegate_run"),
            ("make", self.make, "page_publish"),
            ("make", self.make, "try_app"),
            ("show", self.shows("cards"), "show"),
            ("memory", self.memory_write, "remember"),
        ] {
            if !on {
                out.push((reason(switch), tool(name)));
            }
        }
        if self.approvals_deny {
            out.push((
                APPROVALS_DENIAL.to_string(),
                format!(
                    "forbid (principal in App::\"{app_id}\", action == Action::\"ExecuteTool\", resource) when {{ context has hitl_approved && context.hitl_approved == true }};\n"
                ),
            ));
        }
        let mut names: Vec<&str> = catalog
            .iter()
            .filter(|(name, side)| {
                !OWN_TOOLS.contains(&name.as_str())
                    && name != "remember"
                    && match &self.tools {
                        Tools::All => false,
                        Tools::ReadOnly => *side != SIDE_EFFECT_READ_ONLY,
                        Tools::Named(list) => !list.iter().any(|n| n == name),
                    }
            })
            .map(|(name, _)| name.as_str())
            .filter(|name| policy_safe_name(name))
            .collect();
        names.sort_unstable();
        names.dedup();
        // In groups, so that each gate stays well under the App limit's text ceiling
        // whatever the catalog size (one forbid is at most ~250 bytes).
        for group in names.chunks(TOOLS_PER_GATE) {
            out.push((
                reason("tools"),
                group.iter().map(|n| tool(n)).collect::<String>(),
            ));
        }
        out
    }

    /// The model's note (AS-R30), at most [`NOTE_MAX_BYTES`].
    pub fn note(&self) -> String {
        let mut lines = Vec::new();
        if !self.shows("markdown") {
            lines.push("Reply in plain text; this chat does not show markdown.");
        }
        if !self.ask_user {
            lines.push("You can't ask questions with cards here. If you must ask, ask in plain text and end your turn.");
        }
        if self.preset == "answer" {
            lines.push("If a detail is missing, state your assumption and go on.");
        }
        if self.approvals_deny {
            lines.push("Nothing here can be approved; do not plan steps that need approval.");
        }
        if !self.make {
            lines.push("You can't make pages here; answer in text.");
        }
        lines.push(CONNECTIONS_NOTE);
        let mut out = String::new();
        for line in lines {
            if out.len() + line.len() + 1 > NOTE_MAX_BYTES {
                break;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presets_fill_the_documented_switches() {
        let a = Surface::preset("answer").unwrap();
        assert_eq!(
            a.to_json(),
            json!({"preset":"answer","ask_user":false,"ask_person":false,"approvals":"deny",
                   "delegate":false,"make":false,"memory":"off","tools":"read_only","show":["markdown"]})
        );
        let s = Surface::preset("assistant").unwrap();
        assert!(s.ask_user && !s.ask_person && !s.approvals_deny && !s.delegate && s.make);
        let g = Surface::preset("agent").unwrap();
        assert!(g.ask_person && g.delegate && g.memory_read);
        assert!(Surface::preset("wizard").is_none());
    }

    #[test]
    fn a_put_starts_from_the_preset_or_the_current_record() {
        let cur = Surface::default_record();
        let s = Surface::apply_put(
            &cur,
            &json!({"preset":"assistant","delegate":false,"tools":["b","a","b"]}),
        )
        .unwrap();
        assert_eq!(s.preset, "assistant");
        assert_eq!(s.named_tools(), ["b", "a"]);
        let t = Surface::apply_put(&s, &json!({"memory":"off"})).unwrap();
        assert_eq!(t.preset, "assistant");
        assert!(!t.memory_read && t.make);
    }

    #[test]
    fn bad_switches_are_named() {
        let cur = Surface::default_record();
        let err = |b: Value| Surface::apply_put(&cur, &b).unwrap_err();
        assert!(err(json!({"colour":"blue"})).contains("colour"));
        assert!(err(json!({"preset":"wizard"})).contains("preset"));
        assert!(err(json!({"approvals":"maybe"})).contains("approvals"));
        assert!(err(json!({"tools":[]})).contains("tools"));
        assert!(err(json!({"tools":["bad name"]})).contains("tools"));
        assert!(err(json!({"web":true})).contains("switch 'web' is not built on this version"));
        assert!(err(json!({"show":["markdown","streaming"]})).contains("not built on this version"));
        assert!(err(json!({"memory":"write"})).contains("read_write"));
        assert!(err(json!({"preset":"agent","show":["pages"]})).contains("can't show pages yet"));
        assert!(err(json!({"ask_user":"yes"})).contains("ask_user"));
        assert!(err(json!([1])).contains("object"));
    }

    #[test]
    fn show_is_kept_in_canonical_order() {
        let s = Surface::apply_put(
            &Surface::default_record(),
            &json!({"show":["asks","markdown","asks"]}),
        )
        .unwrap();
        assert_eq!(s.show, ["markdown", "asks"]);
    }

    #[test]
    fn stored_text_round_trips_and_a_bad_row_is_an_error() {
        let s = Surface::preset("assistant").unwrap();
        let text = s.canonical_text();
        assert!(text.starts_with("{\"preset\":\"assistant\",\"ask_user\":true"));
        assert_eq!(Surface::from_stored(&text).unwrap(), s);
        assert_eq!(Surface::from_stored(&text).unwrap().digest(), s.digest());
        assert!(Surface::from_stored("{").is_err());
        assert!(Surface::from_stored("{\"preset\":\"answer\"}").is_err());
        let mut v = s.to_json();
        v["extra"] = json!(1);
        assert!(Surface::from_stored(&v.to_string()).is_err());
    }

    #[test]
    fn a_run_only_narrows() {
        let app = Surface::preset("assistant").unwrap();
        let (s, changed) = app
            .narrow(&json!({"make": false, "tools": "read_only"}))
            .unwrap();
        assert!(changed && !s.make && s.tools == Tools::ReadOnly);
        let (_, same) = app.narrow(&json!({"make": true})).unwrap();
        assert!(!same);
        let err = |b: Value| app.narrow(&b).unwrap_err();
        assert!(err(json!({"delegate": true})).contains("surface.delegate can only narrow"));
        assert!(err(json!({"show": ["markdown", "pages"]})).contains("show"));
        assert!(err(json!({"preset": "agent"})).contains("preset"));
        assert!(err(json!({"digest": "x"})).contains("digest"));
        assert!(err(json!({"web": true})).contains("not built"));
        let listed = Surface::apply_put(&app, &json!({"tools": ["a", "b"]})).unwrap();
        assert!(listed.narrow(&json!({"tools": ["a"]})).is_ok());
        assert!(listed.narrow(&json!({"tools": ["c"]})).is_err());
        assert!(listed.narrow(&json!({"tools": "read_only"})).is_err());
        // From read_only a name list is refused: it could name a tool that changes things.
        let ro = Surface::preset("answer").unwrap();
        assert!(ro.narrow(&json!({"tools": ["kb.write"]})).is_err());
        let answer = Surface::default_record();
        assert!(answer.narrow(&json!({"approvals": "owner"})).is_err());
        assert!(answer.narrow(&json!({"memory": "read"})).is_err());
    }

    #[test]
    fn choose_route_is_an_own_tool() {
        // The `tools` switch never forbids it, even for the narrowest surface (TR-R8).
        assert!(OWN_TOOLS.contains(&"choose_route"));
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let catalog = vec![
            ("choose_route".to_string(), 1),
            ("weather_lookup".to_string(), 2),
        ];
        let s = Surface::preset("answer").unwrap();
        let forbids: String = s
            .forbids(app, &catalog)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert!(forbids.contains("Tool::\"weather_lookup\""));
        assert!(!forbids.contains("choose_route"));
    }

    #[test]
    fn show_values_turn_switches_off() {
        let mut s = Surface::preset("agent").unwrap();
        s.show = vec!["markdown".into()];
        s.apply_show();
        assert!(!s.ask_user && !s.make);
        // The agent preset shows asks but never pages on a shared App: asks stay, make goes.
        let mut c = Surface::preset("agent").unwrap();
        c.apply_show();
        assert!(c.ask_user && !c.make);
    }

    #[test]
    fn a_large_catalog_splits_into_gates_that_each_pass_the_limit_check() {
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let catalog: Vec<(String, i32)> = (0..200)
            .map(|i| (format!("{:0>128}", format!("w{i}")), 3))
            .collect();
        let s = Surface::preset("answer").unwrap();
        let groups: Vec<_> = s
            .forbids(app, &catalog)
            .into_iter()
            .filter(|(r, _)| r.contains("'tools'"))
            .collect();
        assert_eq!(groups.len(), 7);
        let mut seen = 0;
        for (_, text) in &groups {
            vam_security::app_limit::validate_app_limit(text, app).expect("each group fits");
            seen += text.matches("forbid").count();
        }
        assert_eq!(seen, 200, "no forbid is dropped");
    }

    #[test]
    fn generated_switch_forbids_pass_the_limit_check() {
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let catalog = vec![
            ("kb.search".to_string(), 1),
            ("kb.write".to_string(), 3),
            ("write_file".to_string(), 2),
        ];
        for preset in PRESETS {
            let s = Surface::preset(preset).unwrap();
            for (_, text) in s.forbids(app, &catalog) {
                vam_security::app_limit::validate_app_limit(&text, app)
                    .unwrap_or_else(|e| panic!("{preset}: {e}\n{text}"));
            }
        }
    }

    #[test]
    fn each_switch_yields_its_forbid() {
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let catalog = vec![
            ("kb.search".to_string(), 1),
            ("kb.write".to_string(), 3),
            ("write_file".to_string(), 2),
            ("post_message".to_string(), 2),
        ];
        let all: String = Surface::default_record()
            .forbids(app, &catalog)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        for name in [
            "ask_user",
            "ask_person",
            "delegate_run",
            "page_publish",
            "show",
            "remember",
            "kb.write",
        ] {
            assert!(all.contains(&format!("Tool::\"{name}\"")), "{name}");
        }
        for name in ["kb.search", "write_file", "post_message"] {
            assert!(!all.contains(&format!("Tool::\"{name}\"")), "{name}");
        }
        assert!(all.contains("hitl_approved"));
        let agent: String = Surface::preset("agent")
            .unwrap()
            .forbids(app, &catalog)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert!(agent.contains("Tool::\"remember\""));
        // read_write leaves remember to the memory broker's own rules; a run may narrow it.
        let rw = Surface::apply_put(
            &Surface::preset("agent").unwrap(),
            &json!({"memory":"read_write"}),
        )
        .unwrap();
        let rw_text: String = rw
            .forbids(app, &catalog)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert!(!rw_text.contains("Tool::\"remember\""));
        assert_eq!(rw.to_json()["memory"], "read_write");
        assert!(rw.narrow(&json!({"memory":"read"})).is_ok());
        assert!(Surface::preset("agent")
            .unwrap()
            .narrow(&json!({"memory":"read_write"}))
            .is_err());
        assert!(!agent.contains("delegate_run") && !agent.contains("hitl_approved"));
        let listed = Surface::apply_put(
            &Surface::preset("agent").unwrap(),
            &json!({"tools": ["kb.search"]}),
        )
        .unwrap();
        let text: String = listed
            .forbids(app, &catalog)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        assert!(text.contains("kb.write") && !text.contains("Tool::\"kb.search\""));
    }

    #[test]
    fn surface_note_follows_the_switches() {
        let note = Surface::default_record().note();
        assert!(note.contains("ask in plain text and end your turn"));
        assert!(note.contains("state your assumption"));
        assert!(note.contains("Nothing here can be approved"));
        assert!(!note.contains("markdown"));
        assert!(note.len() <= NOTE_MAX_BYTES);
        let mut agent = Surface::preset("agent").unwrap();
        agent.show = vec!["cards".into(), "asks".into()];
        assert_eq!(
            agent.note(),
            format!("Reply in plain text; this chat does not show markdown.\n{CONNECTIONS_NOTE}")
        );
        // Every line on still fits (HH-R46).
        let mut all_off = Surface::default_record();
        all_off.show = Vec::new();
        let note = all_off.note();
        assert!(note.ends_with(CONNECTIONS_NOTE), "{note}");
        assert!(note.len() <= NOTE_MAX_BYTES);
    }

    #[test]
    fn the_answer_shows_effective_switches_and_why_each_is_off() {
        let off = |s: &Surface| -> Vec<(String, String)> {
            s.off_reasons()
                .iter()
                .map(|v| {
                    (
                        v["switch"].as_str().unwrap().to_string(),
                        v["reason"].as_str().unwrap().to_string(),
                    )
                })
                .collect()
        };
        let d = Surface::default_record();
        let names: Vec<String> = off(&d).into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            names,
            ["ask_user", "ask_person", "delegate", "make", "memory"]
        );
        assert_eq!(off(&d)[3].1, OFF_PAGES);
        assert_eq!(off(&d)[0].1, OFF_SET);
        let agent = Surface::preset("agent").unwrap();
        assert!(agent.make && !agent.effective().make);
        assert_eq!(off(&agent), [("make".to_string(), OFF_PAGES.to_string())]);
        let no_asks = Surface::apply_put(&agent, &json!({"show": ["markdown"]})).unwrap();
        assert!(no_asks.ask_user && !no_asks.effective().ask_user);
        assert_eq!(
            off(&no_asks)[0],
            ("ask_user".to_string(), OFF_NO_ASKS.to_string())
        );
        // The record itself is unchanged.
        assert_eq!(no_asks.to_json()["ask_user"], true);
    }

    #[test]
    fn a_make_denial_says_pages_are_not_shown_yet() {
        let forbids = Surface::default_record().forbids("app_aaaaaaaaaaaaaaaaaaaaaaaaaa", &[]);
        for tool in ["page_publish", "try_app"] {
            let (reason, _) = forbids
                .iter()
                .find(|(_, t)| t.contains(&format!("Tool::\"{tool}\"")))
                .unwrap();
            assert_eq!(reason, MAKE_DENIAL, "{tool}");
        }
        let (reason, _) = forbids
            .iter()
            .find(|(_, t)| t.contains("Tool::\"delegate_run\""))
            .unwrap();
        assert_eq!(reason, "app switch 'delegate' is off in this App");
    }

    #[test]
    fn a_record_round_trips() {
        let s = Surface::preset("assistant").unwrap();
        let (back, narrowed) = Surface::from_record(&s.record(true)).unwrap();
        assert_eq!(back, s);
        assert!(narrowed);
    }
}
