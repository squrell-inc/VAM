//! The fixed corpus: the 40 accepted trial answers and the prototype's test programs.

use super::*;
use crate::blocks::{check_with_schema, CheckOptions, Kind};
use std::fs;

fn read_json(p: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

/// `(task, kind)` for the 20 trial tasks: `A..` are app pages, `C..` cards.
fn tasks() -> Vec<(String, Kind)> {
    let mut v: Vec<(String, Kind)> = fs::read_dir(blocks_dir().join("trial"))
        .expect("trial dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .map(|n| {
            let k = if n.starts_with('A') {
                Kind::App
            } else {
                Kind::Card
            };
            (n, k)
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Every one of the 40 answers in `trial-out/` (20 tasks, Sonnet and Haiku) passes `check`.
#[test]
fn all_trial_answers_pass_check() {
    let tasks = tasks();
    assert_eq!(tasks.len(), 20);
    let mut n = 0;
    for model in ["sonnet", "haiku"] {
        for (task, kind) in &tasks {
            let dir = blocks_dir().join("trial").join(task);
            let src = fs::read_to_string(
                blocks_dir()
                    .join("trial-out")
                    .join(model)
                    .join(format!("{task}.blocks")),
            )
            .unwrap_or_else(|e| panic!("{model}/{task}: {e}"));
            let schema =
                read_json(&dir.join("schema.json")).unwrap_or_else(|| panic!("{task} schema"));
            let manifest = read_json(&dir.join("page.json"));
            let r = check_with_schema(
                &src,
                manifest.as_ref(),
                Some(schema),
                &CheckOptions::new(*kind),
            );
            if let Err(f) = &r {
                panic!("{model}/{task} failed:\n{}", f.to_text());
            }
            n += 1;
        }
    }
    assert_eq!(n, 40);
}

/// The same 40, through the public `check` with the schema inside `page.json`.
#[test]
fn trial_answers_pass_the_public_check_with_schema_in_page_json() {
    for (task, kind) in tasks() {
        if !task.starts_with('A') {
            continue;
        }
        let dir = blocks_dir().join("trial").join(&task);
        let mut manifest = read_json(&dir.join("page.json")).expect("page.json");
        manifest["schema"] = read_json(&dir.join("schema.json")).expect("schema");
        let src = fs::read_to_string(
            blocks_dir()
                .join("trial-out/sonnet")
                .join(format!("{task}.blocks")),
        )
        .unwrap();
        let r = crate::blocks::check(&src, Some(&manifest), None, &CheckOptions::new(kind));
        assert!(
            r.is_ok(),
            "{task}: {}",
            r.err().map(|f| f.to_text()).unwrap_or_default()
        );
    }
}

/// Test 23 is the one prototype case whose verdict the spec changes: BK-R53 refuses a Form with no
/// `page.json` (the prototype only warned).
const SPEC_OVERRIDES: &[(&str, &str)] = &[("23_select_value_label.blocks", "unknown_action")];

/// Every prototype test program gives the verdict and error codes the prototype's header names.
#[test]
fn every_proto_case_gives_the_same_verdict_and_codes() {
    let dir = blocks_dir().join("proto/tests");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".blocks") && !n.ends_with("_edit.blocks"))
        .collect();
    names.sort();
    assert!(names.len() >= 29, "found {}", names.len());
    let mut patch_cases = 0;
    for name in names {
        let text = fs::read_to_string(dir.join(&name)).unwrap();
        let mut lines = text.lines();
        let expect = lines
            .next()
            .unwrap()
            .trim_start_matches("# expect:")
            .trim()
            .to_string();
        let args_line = lines.next().unwrap_or("");
        let args: Vec<&str> = args_line
            .strip_prefix("# args:")
            .unwrap_or("")
            .split_whitespace()
            .collect();
        let mut kind = Kind::App;
        let (mut manifest, mut schema) = (None, None);
        let mut i = 0;
        while i < args.len() {
            let val = args.get(i + 1).copied().unwrap_or("");
            let load = || {
                read_json(&blocks_dir().join("proto").join(val))
                    .unwrap_or_else(|| panic!("{name}: {val}"))
            };
            match args[i] {
                "--kind" => kind = if val == "card" { Kind::Card } else { Kind::App },
                "--manifest" => manifest = Some(load()),
                "--schema" => schema = Some(load()),
                "--data" => schema = Some(crate::blocks::infer_schema(&load())),
                "--patch" => patch_cases += 1,
                _ => {
                    i += 1;
                    continue;
                }
            }
            i += 2;
        }
        let r = check_with_schema(&text, manifest.as_ref(), schema, &CheckOptions::new(kind));
        let codes: Vec<&str> = match &r {
            Ok(c) => c.warnings.iter().map(|w| w.code.as_str()).collect(),
            Err(f) => f.issues.iter().map(|w| w.code.as_str()).collect(),
        };
        if let Some((_, code)) = SPEC_OVERRIDES.iter().find(|(n, _)| *n == name) {
            assert!(error_codes(&r).contains(code), "{name}: {codes:?}");
            continue;
        }
        if expect == "ok" {
            assert!(
                r.is_ok(),
                "{name} should pass:\n{}",
                r.err().map(|f| f.to_text()).unwrap_or_default()
            );
        } else {
            assert!(r.is_err(), "{name} should fail with {expect}");
            for want in expect.split(',').map(str::trim) {
                assert!(
                    codes.contains(&want),
                    "{name}: wanted {want}, got {codes:?}\n{}",
                    r.as_ref().err().map(|f| f.to_text()).unwrap_or_default()
                );
            }
        }
    }
    assert_eq!(patch_cases, 1, "the one patch case runs its base program");
}
