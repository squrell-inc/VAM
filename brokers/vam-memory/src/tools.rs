//! The seven tools, with the side effects the manifest declares. The `remember` description and
//! input schema are built from the rules in force (MB-R14); the others are fixed.

use serde_json::json;
use vam_spec::v1::tool_spec::ExecutionProvider;
use vam_spec::v1::{HostExecSpec, SideEffectClass, ToolSpec};

use crate::rules::{Rules, MAX_TEXT_CHARS};

pub const REMEMBER: &str = "remember";
pub const RECALL: &str = "recall";
pub const INGEST: &str = "ingest";
pub const ERASE: &str = "erase";
pub const SUGGEST: &str = "suggest";
pub const LIST: &str = "list";
pub const CHANGE: &str = "change";

const ADAPTER_ID: &str = "broker-memory";

fn spec(name: &str, description: &str, schema: &str, side_effect: SideEffectClass) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        input_schema_json: schema.to_string(),
        execution_provider: Some(ExecutionProvider::HostExec(HostExecSpec {
            adapter_id: ADAPTER_ID.to_string(),
            config: Default::default(),
        })),
        side_effect: side_effect as i32,
        ..Default::default()
    }
}

/// The `remember` description: the rules' `must` lines, the categories, the limit and the forms.
pub fn remember_description(rules: &Rules) -> String {
    let mut d = String::from(
        "Keep a short fact the user told you, or forget, pin or unpin one you kept. \
         Saved facts come back in later conversations.\n\nRules for this node:\n",
    );
    for line in &rules.must {
        d.push_str(&format!("- {line}\n"));
    }
    if rules.may.is_empty() {
        d.push_str("- No category may be saved, so every save is refused.\n");
    } else {
        d.push_str(&format!(
            "- Allowed categories: {}.\n",
            rules.may.join(", ")
        ));
    }
    if !rules.must_not.is_empty() {
        d.push_str(&format!(
            "- Never save these categories: {}.\n",
            rules.must_not.join(", ")
        ));
    }
    d.push_str(&format!(
        "- A fact is at most {MAX_TEXT_CHARS} characters.\n\
         - Never save secrets such as keys, tokens, passwords or private keys: they are refused.\n"
    ));
    if rules.space_memory {
        d.push_str(
            "- scope `personal` is for this user and this agent only; scope `space` is shared \
             by everyone in this Space.\n",
        );
    } else if rules.about_you_on() {
        d.push_str(
            "- scope `personal` is for this user and this agent only; Space memory is off.\n",
        );
    } else {
        d.push_str("- scope is `personal` (this user and this agent only); Space memory is off.\n");
    }
    // ME-R302: said only while the scope is offered.
    if rules.about_you_on() {
        d.push_str(
            "- scope `about_you` is shared with all of this user's agents: use it for a fact \
             that helps all of them, such as how they like to be answered. The user is asked \
             first. Look in memory first. A correction keeps the scope of the fact it corrects, \
             unless the user wants otherwise.\n",
        );
    }
    d.push_str(
        "\nForms, exactly one per call:\n\
         - Save: {text, category, scope, pin?: true}. Answers `Remembered f_<id> (<scope>)`; `(<scope>, already saved)` when the same text was already saved. \
         `memory_similar:` means it was not saved, because facts like it exist: read them and call again with one of the next two forms.\n\
         - Correct a fact: {text, category, scope, replaces: id}. Use it when the user changes or corrects something you kept. The old fact is deleted. Answers `Remembered f_<id> (<scope>), replaced f_<id> (<scope>)`.\n\
         - Keep both: {text, category, scope, keep_both: true}, when the new fact and the similar one are both true.\n\
         - Forget: {forget: id}. Answers `Forgot f_<id> (<scope>)`.\n\
         - Pin: {pin: id}. Answers `Pinned f_<id> (<scope>)`.\n\
         - Unpin: {unpin: id}. Answers `Unpinned f_<id> (<scope>)`.\n\
         An id is the `f_` id an earlier answer gave. An id that is not yours or does not exist \
         answers `memory_not_found:`.",
    );
    d
}

/// The `remember` input schema from the rules.
pub fn remember_schema(rules: &Rules) -> serde_json::Value {
    let mut category = json!({
        "type": "string",
        "description": "What kind of fact this is. Required with text.",
    });
    if !rules.may.is_empty() {
        category["enum"] = json!(rules.may);
    }
    let mut scopes = vec!["personal"];
    if rules.about_you_on() {
        scopes.push("about_you");
    }
    if rules.space_memory {
        scopes.push("space");
    }
    json!({
        "type": "object",
        "properties": {
            "text": {"type": "string", "maxLength": MAX_TEXT_CHARS, "description": "The fact, in the user's words. Save form."},
            "category": category,
            "scope": {"type": "string", "enum": scopes, "description": "Who the fact is for. Required with text."},
            "pin": {"type": ["boolean", "string"], "description": "With text: true keeps the new fact always in view. Alone: the id of a fact to pin."},
            "replaces": {"type": "string", "description": "With text: the id of the fact that the new one corrects. That fact is deleted."},
            "keep_both": {"type": "boolean", "description": "With text: true saves the fact beside a similar one."},
            "forget": {"type": "string", "description": "The id of a fact to forget."},
            "unpin": {"type": "string", "description": "The id of a fact to unpin."}
        },
        "additionalProperties": false
    })
}

fn recall_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "scope": {"type": "string", "enum": ["personal", "space"]},
            "query": {"type": "string", "maxLength": 500},
            "limit": {"type": "integer", "minimum": 1, "maximum": 10}
        },
        "required": ["scope", "query"],
        "additionalProperties": false
    })
}

fn ingest_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "text": {"type": "string", "maxLength": crate::ingest::MAX_EPISODE_CHARS},
            "said_at": {"type": "string", "description": "RFC 3339 time the person sent it."}
        },
        "required": ["text", "said_at"],
        "additionalProperties": false
    })
}

fn erase_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "before": {"type": "integer", "description": "Exactly one of `before`, `id` and `all`. A Space's facts saved up to this time go, in Unix milliseconds."},
            "id": {"type": "string", "description": "One memory of the person."},
            "all": {"type": "string", "enum": ["agent", "about_you"], "description": "One whole list of the person."}
        },
        "additionalProperties": false
    })
}

fn suggest_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    })
}

fn change_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": "string"},
            "text": {"type": "string"},
            "pinned": {"type": "boolean"},
            "scope": {"type": "string", "enum": ["agent", "about_you"]}
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

fn list_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "scope": {"type": "string", "enum": ["agent", "about_you"]},
            "kind": {"type": "string", "enum": ["fact", "message"]},
            "q": {"type": "string", "maxLength": 500},
            "page_size": {"type": "integer", "minimum": 0},
            "before": {
                "type": "object",
                "properties": {"at": {"type": "string"}, "id": {"type": "string"}},
                "required": ["at", "id"],
                "additionalProperties": false
            }
        },
        "additionalProperties": false
    })
}

/// The seven tool specs, in manifest order.
pub fn tool_specs(rules: &Rules) -> Vec<ToolSpec> {
    vec![
        spec(
            REMEMBER,
            &remember_description(rules),
            &remember_schema(rules).to_string(),
            SideEffectClass::MutableLocal,
        ),
        spec(
            RECALL,
            "Search saved facts. Only the host calls this.",
            &recall_schema().to_string(),
            SideEffectClass::ReadOnly,
        ),
        spec(
            INGEST,
            "Keep the person's message. Only the host calls this.",
            &ingest_schema().to_string(),
            SideEffectClass::MutableLocal,
        ),
        spec(
            ERASE,
            "Erase a deleted Space's facts, or a person's memories. Only the host calls this.",
            &erase_schema().to_string(),
            SideEffectClass::MutableLocal,
        ),
        spec(
            SUGGEST,
            "Facts that fit a message. Only the host calls this.",
            &suggest_schema().to_string(),
            SideEffectClass::ReadOnly,
        ),
        spec(
            LIST,
            "What memory keeps about one person. Only the host calls this.",
            &list_schema().to_string(),
            SideEffectClass::ReadOnly,
        ),
        spec(
            CHANGE,
            "Change one of a person's facts. Only the host calls this.",
            &change_schema().to_string(),
            SideEffectClass::MutableLocal,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const CUSTOM: &str = "version: 1\nmust: [\"Only what the user said.\", \"Never guess.\"]\nmay: [likes, dislikes]\nmust_not: [salary, gossip]\nspace_memory: false\nshared_app_memory: false\nretention_days_unused: 30\nmax_facts: { personal: 5, space: 6, pinned: 2 }\n";

    fn remember_spec(rules: &Rules) -> ToolSpec {
        tool_specs(rules)
            .into_iter()
            .find(|t| t.name == REMEMBER)
            .unwrap()
    }

    #[test]
    fn the_description_names_replaces_and_keep_both() {
        let spec = remember_spec(&Rules::default());
        for form in [
            "replaces: id",
            "keep_both: true",
            "`memory_similar:`",
            ", replaced f_",
        ] {
            assert!(spec.description.contains(form), "{form}");
        }
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert_eq!(schema["properties"]["replaces"]["type"], "string");
        assert_eq!(schema["properties"]["keep_both"]["type"], "boolean");
    }

    #[test]
    fn remember_description_follows_the_rules_file() {
        // The defaults.
        let d = Rules::default();
        let spec = remember_spec(&d);
        for line in &d.must {
            assert!(spec.description.contains(line.as_str()));
        }
        for c in d.may.iter().chain(&d.must_not) {
            assert!(spec.description.contains(c.as_str()), "{c}");
        }
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert_eq!(schema["properties"]["category"]["enum"], json!(d.may));
        assert_eq!(
            schema["properties"]["scope"]["enum"],
            json!(["personal", "about_you", "space"])
        );
        assert_eq!(schema["properties"]["text"]["maxLength"], 300);
        assert!(spec.description.contains("300 characters"));

        // A rules file changes the description and the schema; space is left out when off.
        let r = Rules::parse(Path::new("r.yaml"), CUSTOM).unwrap();
        let spec = remember_spec(&r);
        assert!(spec.description.contains("Only what the user said."));
        assert!(spec.description.contains("Never guess."));
        assert!(spec.description.contains("likes, dislikes"));
        assert!(spec.description.contains("salary, gossip"));
        assert!(!spec.description.contains("preference"));
        assert!(spec.description.contains("Space memory is off"));
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert_eq!(
            schema["properties"]["category"]["enum"],
            json!(["likes", "dislikes"])
        );
        assert_eq!(
            schema["properties"]["scope"]["enum"],
            json!(["personal", "about_you"])
        );
        // The forget, pin and unpin forms are described and in the schema.
        for form in ["{forget: id}", "{pin: id}", "{unpin: id}"] {
            assert!(spec.description.contains(form), "{form}");
        }
        for key in ["forget", "pin", "unpin"] {
            assert!(schema["properties"][key].is_object(), "{key}");
        }
        // No allowed category: no empty enum, and the description says so.
        let none = Rules {
            may: vec![],
            ..Rules::default()
        };
        let spec = remember_spec(&none);
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert!(schema["properties"]["category"].get("enum").is_none());
        assert!(spec.description.contains("No category may be saved"));
        // `recall` is fixed and read only.
        let recall = tool_specs(&r)
            .into_iter()
            .find(|t| t.name == RECALL)
            .unwrap();
        assert_eq!(recall.side_effect, SideEffectClass::ReadOnly as i32);
        assert!(recall.input_schema_json.contains("\"query\""));
    }

    #[test]
    fn about_you_is_offered_and_explained() {
        let spec = remember_spec(&Rules::default());
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert!(schema["properties"]["scope"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("about_you")));
        for said in [
            "scope `about_you`",
            "helps all of them, such as how they like to be answered",
            "The user is asked first",
            "Look in memory first",
            "A correction keeps the scope of the fact it corrects",
        ] {
            assert!(spec.description.contains(said), "{said}");
        }
        // `recall` takes no such scope.
        let recall = tool_specs(&Rules::default())
            .into_iter()
            .find(|t| t.name == RECALL)
            .unwrap();
        assert!(!recall.input_schema_json.contains("about_you"));
    }

    #[test]
    fn about_you_off_is_not_named() {
        for space_memory in [true, false] {
            let mut rules = Rules {
                space_memory,
                ..Rules::default()
            };
            rules.max_facts.about_you = 0;
            let spec = remember_spec(&rules);
            assert!(!spec.description.contains("about_you"));
            assert!(!spec.input_schema_json.contains("about_you"));
        }
    }
}
