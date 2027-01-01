//! Unit tests for the Blocks checker, one module per spec Proves line.

use super::{check_with_schema, CheckOptions, Checked, Failed, Kind};
use serde_json::{json, Value};
use std::path::PathBuf;

mod ask;
mod caps;
mod charts;
mod corpus;
mod data;
mod house;
mod html_block;
mod look;
mod menu;
mod pieces;
mod pop_ups;
mod print;
mod render;
mod rows;
mod screens;
mod style;
mod syntax;
mod usage;
mod worn;

pub(super) type Res = Result<Checked, Failed>;

/// `spec/page/blocks/` in the repository.
pub(super) fn blocks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/page/blocks")
}

/// A schema for the small programs below.
pub(super) fn schema() -> Value {
    json!({"type": "object", "properties": {
        "name": {"type": "string"},
        "open": {"type": "integer"},
        "total": {"type": "number"},
        "paused": {"type": "boolean"},
        "due": {"type": "string"},
        "owner": {"type": "object", "properties": {"first": {"type": "string"}}},
        "rows": {"type": "array", "items": {"type": "object", "properties": {
            "id": {"type": "integer"},
            "note": {"type": "string"},
            "amount": {"type": "number"},
            "status": {"type": "string"},
            "done": {"type": "boolean"},
            "when": {"type": "string"}
        }}},
        "cats": {"type": "array", "items": {"type": "object", "properties": {
            "value": {"type": "string"}, "label": {"type": "string"}}}},
        "names": {"type": "array", "items": {"type": "string"}}
    }})
}

pub(super) fn run(src: &str, kind: Kind, manifest: Option<&Value>, schema: Option<Value>) -> Res {
    check_with_schema(src, manifest, schema, &CheckOptions::new(kind))
}

/// A card checked against [`schema`], with no `page.json`.
pub(super) fn card(src: &str) -> Res {
    run(src, Kind::Card, None, Some(schema()))
}

/// An app page checked against [`schema`] and the given `page.json`.
pub(super) fn app(src: &str, manifest: &Value) -> Res {
    run(src, Kind::App, Some(manifest), Some(schema()))
}

pub(super) fn error_codes(r: &Res) -> Vec<&'static str> {
    match r {
        Ok(_) => Vec::new(),
        Err(f) => f
            .issues
            .iter()
            .filter(|i| i.severity == super::Severity::Error)
            .map(|i| i.code.as_str())
            .collect(),
    }
}

pub(super) fn warning_codes(r: &Res) -> Vec<&'static str> {
    let issues = match r {
        Ok(c) => &c.warnings,
        Err(f) => &f.issues,
    };
    issues
        .iter()
        .filter(|i| i.severity == super::Severity::Warning)
        .map(|i| i.code.as_str())
        .collect()
}

#[track_caller]
pub(super) fn assert_ok(r: &Res) {
    if let Err(f) = r {
        panic!("expected ok, got:\n{}", f.to_text());
    }
}

/// Asserts the check failed with `code` among its errors.
#[track_caller]
pub(super) fn assert_code(r: &Res, code: &str) {
    let codes = error_codes(r);
    assert!(
        codes.contains(&code),
        "expected error {code}, got {codes:?}:\n{}",
        match r {
            Ok(_) => "(ok)".to_string(),
            Err(f) => f.to_text(),
        }
    );
}

/// The first issue with `code`.
#[track_caller]
pub(super) fn issue<'a>(r: &'a Res, code: &str) -> &'a super::Issue {
    match r {
        Ok(c) => c.warnings.iter().find(|i| i.code.as_str() == code),
        Err(f) => f.issues.iter().find(|i| i.code.as_str() == code),
    }
    .unwrap_or_else(|| panic!("no issue {code}"))
}

/// The manifest of the petty-cash example.
pub(super) fn petty_manifest() -> Value {
    json!({"format": "blocks/1", "actions": {
        "add_expense": {"input": {
            "note": {"type": "string", "required": true},
            "amount": {"type": "number", "required": true},
            "category": {"type": "string", "required": true, "enum": ["food", "travel"]}}},
        "approve": {"input": {"id": {"type": "integer", "required": true}}}
    }})
}
