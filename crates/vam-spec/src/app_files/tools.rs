//! `tools.json` (full-apps FA-R390): the buttons of an app that call a connected tool. It is the
//! map that an older app writes as `effects` in its `page.json`, with the same rules.

use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};

use super::fault::{Bad, Faults};
use super::Action;
use crate::app_manifest::{check_effects, pointer_segment, ManifestError};

/// The name of the file.
pub(super) const TOOLS: &str = "tools.json";

const EXAMPLE: &str = "Write {\"mark_done\": {\"label\": \"Mark it done\", \"tool\": \
    {\"connection\": \"linear\", \"name\": \"save_issue\"}}}.";

/// The entries of the file as they are written, a name that stands twice too. A JSON map would
/// keep only the last of them.
struct Entries(Vec<(String, Value)>);

/// What is wrong with the file as a whole, and at which line.
type Wrong = (Option<u32>, Bad);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Seen;
        impl<'de> Visitor<'de> for Seen {
            type Value = Entries;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }
        from.deserialize_map(Seen)
    }
}

/// The buttons that have no fault, by name. Their names count with those of `actions`.
pub(super) fn read(source: &str, actions: &[Action], faults: &mut Faults) -> Map<String, Value> {
    let mut tools = Map::new();
    let entries = match entries(source) {
        Ok(entries) => entries,
        Err((line, bad)) => {
            faults.push(bad.at(TOOLS, line, None));
            return tools;
        }
    };
    let taken: Map<String, Value> = actions
        .iter()
        .map(|action| (action.name.clone(), Value::Null))
        .collect();
    let mut seen = HashSet::new();
    for (name, entry) in entries {
        let wrong = if !seen.insert(name.clone()) {
            Some(Bad::new(
                format!("`{name}` stands twice"),
                "Give each tool button its own name.",
            ))
        } else if name == "back" || name.starts_with("go_") {
            Some(Bad::new(
                format!("`{name}`: the name is kept free"),
                "Give the tool button another name: not `back`, and none that starts with `go_`.",
            ))
        } else {
            let one = Value::Object(Map::from_iter([(name.clone(), entry.clone())]));
            check_effects(Some(&one), &taken)
                .err()
                .map(|e| worded(&name, e))
        };
        match wrong {
            Some(bad) => faults.push(bad.at(TOOLS, None, None)),
            None => {
                tools.insert(name, entry);
            }
        }
    }
    tools
}

/// The entries of the file.
fn entries(source: &str) -> Result<Vec<(String, Value)>, Wrong> {
    let not_json = |e: serde_json::Error| {
        let line = u32::try_from(e.line()).ok();
        (line, Bad::new("the file is not JSON", EXAMPLE))
    };
    let value: Value = serde_json::from_str(source).map_err(not_json)?;
    if !value.is_object() {
        return Err((None, Bad::new("the file is no JSON object", EXAMPLE)));
    }
    let Entries(entries) = serde_json::from_str(source).map_err(not_json)?;
    Ok(entries)
}

/// A rule of `effects` that the entry `name` breaks, with its pointer turned into words.
fn worded(name: &str, fault: ManifestError) -> Bad {
    let ManifestError::Invalid { pointer, message } = fault;
    let entry = format!("/effects/{}", pointer_segment(name));
    let inside = pointer.strip_prefix(&entry).unwrap_or_default();
    let inside = inside.trim_start_matches('/');
    let message = message
        .replace("an effect name", "a tool button name")
        .replace("an effect is", "a tool button is");
    let fix = match inside.split('/').next().unwrap_or_default() {
        "label" => "Say in `label` what the button does, as the owner should read it.",
        "tool" => "Write {\"connection\": …, \"name\": …} or {\"broker\": …, \"name\": …}.",
        "args" => "Put a value in as \"{name}\", the whole text, and declare it in `values`.",
        "values" => "Declare each value like {\"type\": \"string\", \"required\": true}.",
        // The name, or the entry as a whole.
        _ if message.contains("name") => "Give the tool button another name.",
        _ => EXAMPLE,
    };
    let wrong = if inside.is_empty() {
        format!("`{name}`: {message}")
    } else {
        format!("`{name}`, {}: {message}", inside.replace('/', " "))
    };
    Bad::new(wrong, fix)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{is_app_file, read, Files};
    use crate::app_core::Fault;

    fn files(tools: &str) -> Files {
        [
            ("app.blocks", "root = Page(\"T\", [])"),
            ("queries.sql", "-- name: items :many\nselect id from t;"),
            (
                "actions.sql",
                "-- name: add :free\ninsert into t default values;",
            ),
            (
                "actions/more.sql",
                "-- name: clear :free\ndelete from t where 1;",
            ),
            ("logic/sort.js", "// name: sort :free\nfunction sort() {}\n"),
            ("tables.sql", "create table t (id integer primary key);"),
            ("tools.json", tools),
        ]
        .into_iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
    }

    fn faults(tools: &str) -> Vec<Fault> {
        read(&files(tools)).expect_err(tools)
    }

    #[test]
    fn tools_json_is_the_map_of_effects() {
        assert!(is_app_file("tools.json"));
        let tools = json!({
            "mark_done": {
                "label": "Mark the ticket done",
                "tool": { "connection": "linear", "name": "save_issue" },
                "args": { "id": "{ticket}", "state": "Done" },
                "values": { "ticket": { "type": "string", "required": true } },
            },
            "ping": { "label": "Ping", "tool": { "broker": "vam.notify", "name": "send" } },
        });
        let app = read(&files(&tools.to_string())).unwrap();
        assert_eq!(serde_json::Value::Object(app.tools), tools);
        assert!(read(&files("{}")).unwrap().tools.is_empty());
    }

    #[test]
    fn a_tool_button_breaks_a_rule_of_effects_by_file_and_entry() {
        let good = json!({ "label": "L", "tool": { "connection": "linear", "name": "n" } });
        let with = |key: &str, value: serde_json::Value| {
            let mut entry = good.clone();
            entry[key] = value;
            json!({ "mail": entry }).to_string()
        };
        let named = |name: &str| json!({ name: good }).to_string();
        for (tools, wrong) in [
            (named("Mail!"), "`Mail!`: a tool button name is [a-z]"),
            (
                named("add"),
                "`add`: a tool button name cannot also be an action",
            ),
            (named("clear"), "`clear`: a tool button name cannot also be"),
            (named("sort"), "`sort`: a tool button name cannot also be"),
            (named("back"), "`back`: the name is kept free"),
            (named("go_people"), "`go_people`: the name is kept free"),
            (
                json!({ "mail": 3 }).to_string(),
                "`mail`: a tool button is a map",
            ),
            (
                with("label", json!(" ")),
                "`mail`, label: label is required",
            ),
            (with("label", json!("x".repeat(81))), "`mail`, label: label"),
            (
                with("tool", json!("linear")),
                "`mail`, tool: tool must be {connection",
            ),
            (
                with("tool", json!({ "connection": "a", "name": "" })),
                "`mail`, tool name: name must be a non-empty string",
            ),
            (with("args", json!([])), "`mail`, args: args must be a map"),
            (
                with("args", json!({ "id": "{who}" })),
                "`mail`, args id: `{who}` is not declared in values",
            ),
            (
                with("args", json!({ "id": "a {who}" })),
                "must be the whole string",
            ),
            (
                with("values", json!({ "rows": { "type": "list" } })),
                "`mail`, values rows type: type must be",
            ),
        ] {
            let faults = faults(&tools);
            assert_eq!(faults.len(), 1, "{tools}: {faults:?}");
            assert_eq!(faults[0].file, "tools.json");
            assert!(faults[0].wrong.contains(wrong), "{tools}: {faults:?}");
            assert!(!faults[0].fix.is_empty(), "{tools}: {faults:?}");
        }
    }

    #[test]
    fn no_name_stands_twice_and_the_file_is_one_object() {
        let entry = r#"{"label": "L", "tool": {"connection": "c", "name": "n"}}"#;
        let twice = faults(&format!("{{\"mail\": {entry}, \"mail\": {entry}}}"));
        assert_eq!(twice.len(), 1, "{twice:?}");
        assert!(twice[0].wrong.contains("`mail` stands twice"), "{twice:?}");

        let broken = faults("{\n  \"mail\": }");
        assert_eq!(
            (broken[0].wrong.as_str(), broken[0].line),
            ("the file is not JSON", Some(2))
        );
        for other in ["[]", "null", "3"] {
            assert_eq!(faults(other)[0].wrong, "the file is no JSON object");
        }
    }
}
