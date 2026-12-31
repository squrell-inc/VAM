//! The built-in `vam-pages` skill (spec `spec/features/harness-pages/1-built-in-pages-skill.md`,
//! HP-R1 to HP-R9, and `spec/features/app-look/2-look-and-layout.md`, AL-R260 to AL-R263).
//!
//! Text only: what to make (reply, card, document, deck or app) and how to write each, with the
//! Blocks reference appended verbatim from `spec/page/blocks/reference.md` at build time, so the
//! two cannot drift. vamd writes it into every session skills folder it seeds hosted skills into;
//! the guest lists it only when the run may call `page_publish` and `load_skill`.

use std::borrow::Cow;
use std::path::Path;

/// The skill's folder name and catalog id.
pub const SKILL_ID: &str = "vam-pages";

/// `SKILLS.md`: the skill's own text, then the Blocks reference exactly as in the repository.
pub const SKILLS_MD: &str = concat!(
    include_str!("../skills/vam-pages/SKILLS.head.md"),
    include_str!("../../../spec/page/blocks/reference.md")
);

/// `apps.md`: how to build an app made of files (full-apps FA-R105), and the starter app whole, put
/// together from its real files (FA-R106).
pub const APPS_MD: &str = concat!(
    include_str!("../skills/vam-pages/apps.head.md"),
    "`apps/todo/app.blocks`\n```\n",
    include_str!("../skills/vam-pages/starter/app.blocks"),
    "```\n",
    "\n`apps/todo/queries.sql`\n```\n",
    include_str!("../skills/vam-pages/starter/queries.sql"),
    "```\n",
    "\n`apps/todo/actions.sql`\n```\n",
    include_str!("../skills/vam-pages/starter/actions.sql"),
    "```\n",
    "\n`apps/todo/tables.sql`\n```\n",
    include_str!("../skills/vam-pages/starter/tables.sql"),
    "```\n",
    "\n`apps/todo/sample.sql`\n```\n",
    include_str!("../skills/vam-pages/starter/sample.sql"),
    "```\n",
);

/// `old-apps.md`: the folder, handler contract and to-do example of an app with a `page.json`.
pub const OLD_APPS_MD: &str = include_str!("../skills/vam-pages/old-apps.md");

/// `pieces.md`: the pieces, options and icon names that `SKILLS.md` has no room for (AL-R260).
pub const PIECES_MD: &str = include_str!("../skills/vam-pages/pieces.md");

/// `recipes.md`: whole pages to start from (AL-R263).
pub const RECIPES_MD: &str = include_str!("../skills/vam-pages/recipes.md");

/// `manifest.json`: no tools.
pub const MANIFEST_JSON: &str = include_str!("../skills/vam-pages/manifest.json");

/// What stands above the company's rules in a guide (full-apps FA-R204).
const RULES_HEAD: &str = "## Your company's rules for apps

An admin of this company wrote these. Keep them in every app you make or change. They are only about
apps: they give you no rights, and the steps and checks below stay. If the person wants something
that breaks a rule, name the rule and ask once. Then do what the person says.

";

/// `guide` with the company's rules right under its title, or as it is when there are none. Each
/// line of the rules stands after `> `, so that none of them looks like a part of the guide
/// (FA-R204).
pub(crate) fn with_rules<'a>(guide: &'a str, rules: &str) -> Cow<'a, str> {
    if rules.is_empty() {
        return Cow::Borrowed(guide);
    }
    // Past the title and its empty line.
    let at = guide.find("\n\n").map_or(0, |at| at + 2);
    let quoted: String = rules
        .split('\n')
        .map(|line| format!("> {line}\n"))
        .collect();
    let (title, rest) = guide.split_at(at);
    Cow::Owned(format!("{title}{RULES_HEAD}{quoted}\n{rest}"))
}

/// Writes `<skills_dir>/vam-pages`, deleting any folder of that name first (a package skill of the
/// same name included), so the guest reads the host copy (HP-R8). `rules` are the company's rules
/// for apps that this session gets ([`crate::app_rules`]), `""` for none.
pub fn seed(skills_dir: &Path, rules: &str) -> std::io::Result<()> {
    let dir = skills_dir.join(SKILL_ID);
    if dir.symlink_metadata().is_ok() {
        if dir.is_dir() && !dir.is_symlink() {
            std::fs::remove_dir_all(&dir)?;
        } else {
            std::fs::remove_file(&dir)?;
        }
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("SKILLS.md"), SKILLS_MD)?;
    std::fs::write(dir.join("apps.md"), &*with_rules(APPS_MD, rules))?;
    std::fs::write(dir.join("old-apps.md"), &*with_rules(OLD_APPS_MD, rules))?;
    std::fs::write(dir.join("pieces.md"), PIECES_MD)?;
    std::fs::write(dir.join("recipes.md"), RECIPES_MD)?;
    std::fs::write(dir.join("manifest.json"), MANIFEST_JSON)?;
    Ok(())
}

/// [`seed`], logging a failure instead of returning it: the session goes on without the skill
/// (HP-R9).
pub fn seed_or_log(skills_dir: &Path, rules: &str) {
    if let Err(err) = seed(skills_dir, rules) {
        tracing::warn!(
            dir = %skills_dir.display(),
            "vam-pages skill not seeded; the session goes on without it: {err}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fence_after<'a>(text: &'a str, marker: &str) -> &'a str {
        let at = text.find(marker).expect("marker") + marker.len();
        let rest = &text[at..];
        let open = rest.find("```").expect("open fence");
        let body = &rest[open + 3..];
        let body = &body[body.find('\n').expect("fence line") + 1..];
        &body[..body.find("```").expect("close fence")]
    }

    #[test]
    fn vam_pages_skill_files_are_built_in() {
        assert!(SKILLS_MD.starts_with("---\nname: vam-pages\n"));
        let desc = SKILLS_MD
            .lines()
            .find_map(|l| l.strip_prefix("description:"))
            .expect("description");
        for word in ["card", "document", "deck", "app", "Load this skill before"] {
            assert!(desc.contains(word), "description lacks {word}");
        }
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST_JSON).unwrap();
        assert_eq!(manifest["tools"], serde_json::json!([]));
        assert!(!APPS_MD.is_empty());
    }

    #[test]
    fn vam_pages_carries_the_blocks_reference_verbatim() {
        let reference = include_str!("../../../spec/page/blocks/reference.md");
        assert!(SKILLS_MD.ends_with(reference));
    }

    #[test]
    fn vam_pages_has_the_rubric() {
        for row in [
            "| A short answer | A plain reply, no page |",
            "| A few numbers or a status to look at again | A card |",
            "| The same, and the data changes | A card with a `refresh` note",
            "| Long, to read or send | A document |",
            "| To present | A deck |",
            "| Data the person edits over time | Offer an app; make it only after the person says yes |",
            "At most one offer per reply.",
            "Never make a page about a page.",
        ] {
            assert!(SKILLS_MD.contains(row), "missing: {row}");
        }
    }

    #[test]
    fn vam_pages_has_the_rules() {
        for rule in [
            "Never answer with React, JSX, HTML or other code for the person to run.",
            "`kind: \"document\"`",
            "Never leave it only as a `.md` or text file.",
            "Never hand it to another agent.",
            "Never invent numbers.",
            "publish in your **next** step",
            "`page_refused` or `manifest_invalid`",
            "Stop after three tries",
        ] {
            assert!(SKILLS_MD.contains(rule), "missing: {rule}");
        }
    }

    /// The guide shows a side column, and its app example uses one: with a stack as the only example,
    /// agents wrote every app in one column.
    #[test]
    fn vam_pages_teaches_a_layout_that_uses_the_width() {
        for part in [
            "## Layout of an app",
            "Choose a screen shape before you write.",
            "At most three groups under one another",
            "a form never stands above it",
        ] {
            assert!(SKILLS_MD.contains(part), "missing: {part}");
        }
        let program = fence_after(SKILLS_MD, "## Example: app");
        assert!(program.contains("span: 2") && program.contains("cols: 3"));
        let manifest = serde_json::json!({ "v": 1, "format": "blocks/1", "actions": {
            "add_expense": { "input": {
                "note": { "type": "string", "required": true },
                "amount": { "type": "number", "required": true },
                "category": { "type": "string", "required": true } } },
            "approve": { "input": { "id": { "type": "integer", "required": true } } }
        } });
        let data = serde_json::json!({
            "updated_at": "2026-12-27T09:00:00Z", "balance": 120.5, "pending_count": 1,
            "categories": ["Travel"],
            "expenses": [{ "id": 1, "date": "2026-12-21", "note": "Taxi", "amount": 45.0,
                "status": "pending" }]
        });
        let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
        let checked = vam_spec::blocks::check(program, Some(&manifest), Some(&data), &opts)
            .expect("the app example passes the Blocks check");
        assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    }

    #[test]
    fn vam_pages_has_the_how_to_sections() {
        for part in [
            "## Making a card",
            "snapshot.json",
            "`kind: \"card\"`",
            "`size`",
            "`refresh`",
            "**Pin**",
            "## Refreshing a pinned card",
            "publish the same path without\n`size`",
            "its `size` (see Sizes)",
            "## Sizes",
            "| `1x1` | One number |",
            "| `4x3` | A bigger app. It about fills a laptop screen |",
            "Never use a size outside this list.",
            "update without `size` keeps the old one",
            "## Making a document or a deck",
            "no `<script>`",
            "`kind: \"deck\"`",
            "## Making an app",
            "/mnt/drive9/skills/vam-pages/apps.md",
        ] {
            assert!(SKILLS_MD.contains(part), "missing: {part}");
        }
    }

    /// Size of the test step that told agents to delete `data/app.db` (UA-R56).
    const OLD_TEST_STEP_BYTES: usize = 377;

    #[test]
    fn vam_pages_app_example_passes_the_checks() {
        for part in [
            "page.json",
            "page.blocks",
            "handler",
            "data/snapshot.json",
            "stdin",
            "stdout",
            "`run`",
            "`kind: \"app\"`",
        ] {
            assert!(OLD_APPS_MD.contains(part), "apps.md lacks {part}");
        }
        // UA-R56: the test step works on a copy, and no step deletes an app's data.
        let from = OLD_APPS_MD.find("\n2. ").expect("step 2");
        let step = &OLD_APPS_MD[from..from + OLD_APPS_MD[from..].find("\n3. ").expect("step 3")];
        for part in [
            "`try_app`",
            "`data: \"copy\"`",
            "`notPressed`",
            "`/tmp`",
            "`run`",
        ] {
            assert!(step.contains(part), "step 2 lacks {part}");
        }
        assert!(
            step.len() <= OLD_TEST_STEP_BYTES,
            "step 2: {} bytes",
            step.len()
        );
        assert!(!OLD_APPS_MD.contains("rm -"), "apps.md deletes files");
        assert!(!OLD_APPS_MD.contains("remove the test data"));
        let manifest: serde_json::Value =
            serde_json::from_str(fence_after(OLD_APPS_MD, "`apps/todo/page.json`")).unwrap();
        let parsed = crate::app_manifest::validate(&manifest).expect("example page.json is valid");
        let (snap, data) = (
            parsed.snapshot.expect("snapshot"),
            parsed.data_folder.expect("dataFolder"),
        );
        assert!(snap.starts_with(&format!("{data}/")));
        let program = fence_after(OLD_APPS_MD, "`apps/todo/page.blocks`");
        let snapshot: serde_json::Value =
            serde_json::from_str(r#"{"todos": [], "open_count": 0}"#).unwrap();
        assert!(OLD_APPS_MD
            .contains(r#"`apps/todo/data/snapshot.json`: `{"todos": [], "open_count": 0}`"#));
        let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
        // With its schema the example draws for the starting data and for data that lacks fields.
        assert!(manifest["schema"].is_object());
        for data in [
            snapshot,
            serde_json::json!({}),
            serde_json::json!({ "open_count": 1 }),
            serde_json::json!({ "open_count": 1, "todos": [{ "id": 1 }] }),
        ] {
            let checked = vam_spec::blocks::check(program, Some(&manifest), Some(&data), &opts)
                .expect("example page.blocks passes the Blocks check");
            vam_spec::blocks::render(&checked, &data, &Default::default(), &NoFiles)
                .unwrap_or_else(|issues| panic!("{data} is not drawn: {issues:?}"));
        }
        assert!(OLD_APPS_MD.contains("`page.json` `actions` or `effects`"));

        // UA-R14: both actions are marked and described, and the example publishes with no warning.
        let app = crate::app_manifest::validate(&manifest).unwrap();
        for name in &app.actions {
            let action = &manifest["actions"][name];
            assert!(action["askFirst"].is_boolean(), "{name}");
            assert!(action["description"].is_string(), "{name}");
        }
        let checked = vam_spec::blocks::check(program, Some(&manifest), None, &opts).unwrap();
        crate::app_manifest::check_publish_rules(&app, &checked.asking_actions)
            .expect("the example passes the publish rules");
        assert!(crate::app_manifest::risky_name_warnings(&app).is_empty());
        assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
        let words = OLD_APPS_MD.split_whitespace().collect::<Vec<_>>().join(" ");
        for sentence in [
            "Every entry in `actions` needs `askFirst`",
            "- `true` when the press deletes, sends, pays, approves, can't be undone or reaches other people, or when the page asks \"Are you sure?\"",
            "- `false` for the rest.",
            "Read `warnings` in the answer",
            "which buttons you may press freely and which ask them first",
            // UA-R15
            "\"by\": {\"kind\": \"person\", \"name\": \"Ana\"}}` (`by`: who pressed; `kind` is `person` or `agent`)",
            "Save all rows or none",
            "Only an agent can send rows",
        ] {
            assert!(words.contains(sentence), "apps.md lacks: {sentence}");
        }
    }

    /// UA-R15.
    #[test]
    fn the_list_example_passes_the_checks() {
        let mut manifest: serde_json::Value =
            serde_json::from_str(fence_after(OLD_APPS_MD, "`apps/todo/page.json`")).unwrap();
        let example: serde_json::Value =
            serde_json::from_str(fence_after(OLD_APPS_MD, "## Many rows in one press")).unwrap();
        manifest["actions"]["add_many"] = example["add_many"].clone();
        let app = crate::app_manifest::validate(&manifest).expect("the list example is valid");
        let program = fence_after(OLD_APPS_MD, "`apps/todo/page.blocks`");
        let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
        let checked = vam_spec::blocks::check(program, Some(&manifest), None, &opts).unwrap();
        assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
        crate::app_manifest::check_publish_rules(&app, &checked.asking_actions).unwrap();
        let rows = serde_json::json!({ "rows": [{ "title": "a" }, { "title": "b" }] });
        crate::page_calls::check_input(
            manifest.pointer("/actions/add_many/input"),
            rows.as_object().unwrap(),
        )
        .expect("rows pass the example's own check");
    }

    /// One line for each run of white space, so that a sentence is found however it is wrapped.
    fn flat(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// FA-R105: each row of its table, in its order, and FA-R99.
    #[test]
    fn the_guide_for_apps_made_of_files_says_each_part_in_order() {
        let text = flat(APPS_MD);
        let mut from = 0;
        for part in [
            // The folder.
            "| `app.blocks` |",
            "| `queries.sql` |",
            "| `actions.sql` |",
            "| `tables.sql` |",
            "| `sample.sql` |",
            "| `changes/` |",
            "Never write `page.json` or anything in `data/`: VAM makes them.",
            "Where the Blocks guide says `page.json`, read `actions.sql`.",
            "An app folder that has a `page.json` is of the older kind",
            "a button that calls a connected tool or takes a list of rows: then write the whole app",
            // Steps.
            "## Steps",
            "`data: \"sample\"`, then with `\"empty\"`. If the app is published, also with `\"copy\"`",
            "`notPressed`",
            "No `try_app`? Publish, and tell the person that it is untested.",
            "In your **next** step, call `page_publish`",
            "`kind: \"app\"`",
            "Read `warnings` too.",
            "Reply in one or two lines",
            "which buttons you may press alone and which ask them first",
            "When a button can do what the person asks, press it with `use_app`. Never change the app's data in another way.",
            "`use_app` also reaches apps shared with the person, by the page id in its list.",
            "A shared app's data is real for everybody who uses it.",
            "A fine test doesn't promise a publish",
            // Questions and actions.
            "`-- name: todos :many`",
            "`-- name: totals :one`",
            "`data.totals.open`",
            "Name every column",
            "at most 200 rows",
            "## Actions",
            "`text`, `integer`, `number`, `date`, `boolean`",
            "A value with a default",
            "`:free` lets an agent press alone; `:ask` asks the person first.",
            "Use `:ask` when",
            "a `check` in the table",
            "`raise(abort, 'Say why')`",
            // Tables.
            "## Tables",
            "notes for agents",
            "`date('now')` is the day in UTC",
            "let them choose it with a `Date` field",
            "Not allowed: `pragma`, `attach`",
            // Changes.
            "## Changing the tables of a published app",
            "a new column stands last",
            "A published change file never changes",
            "Keep a column that has values, and leave it out of the page.",
            "make the table anew",
            "First drop views and triggers that use it, and make them again at the end, and the table's indexes.",
            // Not possible yet, and the example.
            "## Not possible yet",
            "`screens/`, `parts/`, `logic/`, `design/`, `look.json`",
            "## Example: to-do app",
        ] {
            let at = text[from..]
                .find(part)
                .unwrap_or_else(|| panic!("apps.md lacks, or has too early: {part}"));
            from += at + part.len();
        }
        // FA-R99, with all that only a publish judges.
        let line = "A fine test doesn't promise a publish, as the machine has no published version: \
                    only `page_publish` judges edited or removed published change files, whether old \
                    tables plus changes give `tables.sql`, a change too slow on the data, title, \
                    size, layout, and files that no earlier step saved.";
        assert!(text.contains(line), "apps.md lacks the line of FA-R99");
        // No step writes or deletes in `data/`.
        for part in ["rm ", "data/app.db", "data/snapshot.json", "handler.py"] {
            assert!(!APPS_MD.contains(part), "apps.md has {part}");
        }
        assert_eq!(APPS_MD.matches("`data/`").count(), 1);
    }

    /// FA-R106: the starter app stands in the guide as it is in the repository.
    #[test]
    fn the_guide_holds_the_starter_app_whole() {
        for (name, file) in [
            (
                "app.blocks",
                include_str!("../skills/vam-pages/starter/app.blocks"),
            ),
            (
                "queries.sql",
                include_str!("../skills/vam-pages/starter/queries.sql"),
            ),
            (
                "actions.sql",
                include_str!("../skills/vam-pages/starter/actions.sql"),
            ),
            (
                "tables.sql",
                include_str!("../skills/vam-pages/starter/tables.sql"),
            ),
            (
                "sample.sql",
                include_str!("../skills/vam-pages/starter/sample.sql"),
            ),
        ] {
            assert!(file.ends_with('\n'), "{name}");
            let block = format!("`apps/todo/{name}`\n```\n{file}```\n");
            assert!(APPS_MD.contains(&block), "{name}");
        }
    }

    /// FA-R104: every file that a file of the skill names is there after a seed.
    #[test]
    fn each_link_of_the_skill_leads_to_a_file() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), "").unwrap();
        let skill = dir.path().join(SKILL_ID);
        for text in [SKILLS_MD, APPS_MD, OLD_APPS_MD, PIECES_MD, RECIPES_MD] {
            for link in text.split("/mnt/drive9/skills/vam-pages/").skip(1) {
                let name = link.split('`').next().unwrap();
                assert!(skill.join(name).is_file(), "{name}");
            }
            for span in code_spans(text).iter().filter(|s| {
                [
                    "SKILLS.md",
                    "apps.md",
                    "old-apps.md",
                    "pieces.md",
                    "recipes.md",
                ]
                .contains(s)
            }) {
                assert!(skill.join(span).is_file(), "{span}");
            }
        }
        // Every new app is sent to `apps.md`, which sends only old ones on.
        assert!(SKILLS_MD.contains("/mnt/drive9/skills/vam-pages/apps.md"));
        assert!(!SKILLS_MD.contains("old-apps.md"));
        assert!(APPS_MD.contains("/mnt/drive9/skills/vam-pages/old-apps.md"));
        assert!(RECIPES_MD.contains("`old-apps.md`") && RECIPES_MD.contains("`apps.md`"));
    }

    struct NoFiles;

    impl vam_spec::blocks::FileSource for NoFiles {
        fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, vam_page::ReadError> {
            Err(vam_page::ReadError::Missing)
        }
    }

    #[test]
    fn the_effects_example_passes_validate_and_the_blocks_check() {
        let mut manifest: serde_json::Value =
            serde_json::from_str(fence_after(OLD_APPS_MD, "`apps/todo/page.json`")).unwrap();
        let example: serde_json::Value = serde_json::from_str(fence_after(
            OLD_APPS_MD,
            "## Buttons that call a connected tool",
        ))
        .unwrap();
        manifest["effects"] = example["effects"].clone();
        let parsed = crate::app_manifest::validate(&manifest).expect("effects example is valid");
        assert_eq!(parsed.effects, ["file_issue"]);
        let button = r#"Button("File issue", "file_issue", values: {title: item.title})"#;
        assert!(OLD_APPS_MD.contains(button));
        let program = fence_after(OLD_APPS_MD, "`apps/todo/page.blocks`")
            .replace("actions: [Button(", &format!("actions: [{button}, Button("));
        assert!(program.contains(button));
        let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
        vam_spec::blocks::check(&program, Some(&manifest), None, &opts)
            .expect("a button that uses the effect passes the Blocks check");
    }

    /// A page of the guide as an app: it passes the check, and nothing is said about it.
    #[track_caller]
    fn passes_quietly(program: &str, manifest: &serde_json::Value, data: &serde_json::Value) {
        let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
        let checked = vam_spec::blocks::check(program, Some(manifest), Some(data), &opts)
            .unwrap_or_else(|failed| panic!("{}", failed.to_text()));
        assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
        assert_eq!(
            vam_spec::blocks::layout::warnings(&checked.program),
            [""; 0]
        );
        vam_spec::blocks::render(&checked, data, &Default::default(), &NoFiles)
            .unwrap_or_else(|issues| panic!("not drawn: {issues:?}"));
    }

    /// AL-R260
    #[test]
    fn the_pieces_example_passes_the_check() {
        let program = fence_after(PIECES_MD, "## Example: app with a menu");
        let manifest = serde_json::json!({ "v": 1, "format": "blocks/1", "actions": {
            "start_week": { "input": {} },
            "finish": { "input": { "id": { "type": "integer", "required": true } } }
        } });
        assert!(PIECES_MD.contains("`start_week {}`, `finish {id: integer required}`"));
        let data = serde_json::json!({
            "updated_at": "2026-12-27T09:00:00Z", "open": 1, "hours": 31, "late": 1,
            "weeks": [{ "week": "50", "hours": 28 }, { "week": "51", "hours": 31 }],
            "tasks": [{ "id": 1, "title": "Send the plan", "who": "Asha Rao" }],
            "projects": [{ "name": "Harbour", "done": 60 }],
            "people": [{ "name": "Asha Rao" }]
        });
        passes_quietly(program, &manifest, &data);
        for sentence in [
            "| 2 to 4 views | `Tabs` |",
            "| 5 to 8 views | `Nav` |",
            "Put the main number first: a widget on the dashboard shows only the first screen.",
            "Never start the first screen with a `Banner`",
            "Put the main\n  button there.",
            "put words beside it",
        ] {
            assert!(PIECES_MD.contains(sentence), "missing: {sentence}");
        }
        let head = SKILLS_MD.split_whitespace().collect::<Vec<_>>().join(" ");
        for sentence in [
            "first read `/mnt/drive9/skills/vam-pages/pieces.md`",
            "Read `/mnt/drive9/skills/vam-pages/pieces.md`",
            "Read `/mnt/drive9/skills/vam-pages/recipes.md`, choose the closest",
            "change the layout and publish once more. If the warning stays, leave it",
        ] {
            assert!(head.contains(sentence), "missing: {sentence}");
        }
    }

    /// The text between single backticks, outside the examples.
    fn code_spans(text: &str) -> Vec<&str> {
        let prose = text.split("```").step_by(2);
        prose
            .flat_map(|p| p.split('`').skip(1).step_by(2))
            .collect()
    }

    fn words(span: &str) -> impl Iterator<Item = &str> {
        span.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
    }

    /// AL-R261: an option counts only in a span that also names its piece, because `tone` or `size`
    /// of another piece says nothing about this one.
    #[test]
    fn the_guide_names_everything_in_the_catalog() {
        let catalog = vam_spec::blocks::catalog().unwrap();
        let mut spans = code_spans(include_str!("../../../spec/page/blocks/reference.md"));
        spans.extend(code_spans(PIECES_MD));
        let mut missing = Vec::new();
        for piece in &catalog.components {
            let own: Vec<&&str> = (spans.iter())
                .filter(|span| words(span).any(|word| word == piece.name))
                .collect();
            if own.is_empty() {
                missing.push(piece.name.clone());
            }
            // The parts that a piece takes by position are shown by what goes there, not by name.
            let options = (piece.props.iter()).filter(|p| !piece.positional.contains(&p.name));
            for option in options {
                if !own.iter().any(|s| words(s).any(|w| w == option.name)) {
                    missing.push(format!("{} {}", piece.name, option.name));
                }
            }
        }
        for option in &catalog.common {
            if !spans.iter().any(|s| words(s).any(|w| w == option.name)) {
                missing.push(option.name.clone());
            }
        }
        // Words like `list` and `link` stand elsewhere too, so icons count only in their list.
        let list = PIECES_MD.split("\n## ").find(|s| s.starts_with("Icons"));
        let listed = code_spans(list.expect("the icon list"));
        for icon in &catalog.icons {
            if !listed.contains(&icon.as_str()) {
                missing.push(format!("icon {icon}"));
            }
        }
        assert_eq!(missing, [""; 0], "in neither reference.md nor pieces.md");
        // Nor does the list offer an icon that doesn't exist.
        for name in listed {
            assert!(catalog.icons.iter().any(|icon| icon == name), "{name}");
        }
    }

    /// AL-R262: a guide that breaks its own advice teaches nothing.
    #[test]
    fn the_guides_examples_bring_no_warning() {
        let mut pages = 0;
        for text in [SKILLS_MD, APPS_MD, OLD_APPS_MD, PIECES_MD, RECIPES_MD] {
            for fence in text.split("```").skip(1).step_by(2) {
                let program = fence.split_once('\n').expect("a fence line").1;
                if !program.starts_with("root = ") {
                    continue;
                }
                let program = vam_spec::blocks::parse(program).expect("an example is readable");
                assert_eq!(vam_spec::blocks::layout::warnings(&program), [""; 0]);
                pages += 1;
            }
        }
        // Card, chart, app; the two to-dos; menu; four recipes.
        assert_eq!(pages, 10);
    }

    /// AL-R263
    #[test]
    fn every_recipe_passes_the_check() {
        let names: Vec<&str> = (RECIPES_MD.lines())
            .filter_map(|line| line.strip_prefix("## "))
            .collect();
        assert_eq!(names, ["numbers", "records", "form", "work list"]);
        let example: serde_json::Value =
            serde_json::from_str(fence_after(OLD_APPS_MD, "`apps/todo/page.json`")).unwrap();
        for name in names {
            assert!(RECIPES_MD.contains(&format!("| {name} |")), "{name}");
            let recipe = RECIPES_MD
                .split("\n## ")
                .find(|s| s.starts_with(name))
                .unwrap();
            let parts: Vec<&str> = (recipe.split("```").skip(1).step_by(2))
                .map(|fence| fence.split_once('\n').unwrap().1)
                .collect();
            let [program, actions, data] = parts[..] else {
                panic!("{name} has {} parts", parts.len());
            };
            // In the page.json of apps.md, as an agent would write it.
            let mut manifest = example.clone();
            manifest.as_object_mut().unwrap().remove("schema");
            manifest["actions"] = serde_json::from_str(actions).unwrap();
            let data: serde_json::Value = serde_json::from_str(data).unwrap();
            passes_quietly(program, &manifest, &data);
            let app = crate::app_manifest::validate(&manifest).expect(name);
            let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
            let checked =
                vam_spec::blocks::check(program, Some(&manifest), Some(&data), &opts).unwrap();
            crate::app_manifest::check_publish_rules(&app, &checked.asking_actions).expect(name);
            assert!(crate::app_manifest::risky_name_warnings(&app).is_empty());
        }
    }

    #[test]
    fn vam_pages_print_example_passes_the_print_css_check() {
        struct One(&'static str);
        impl vam_spec::blocks::FileSource for One {
            fn read(&self, path: &str, _: usize) -> Result<Vec<u8>, vam_page::ReadError> {
                match path {
                    "print.css" => Ok(self.0.as_bytes().to_vec()),
                    _ => Err(vam_page::ReadError::Missing),
                }
            }
        }
        assert!(OLD_APPS_MD.contains(r#""printCss": "print.css""#));
        let css = vam_spec::blocks::print_css(
            "print.css",
            &One(fence_after(OLD_APPS_MD, "`apps/todo/print.css`")),
        )
        .expect("example print.css passes the check");
        assert!(
            css.contains("landscape") && css.contains(".vam-b-tabpanel"),
            "{css}"
        );
    }

    #[test]
    fn vam_pages_stays_within_its_size() {
        assert!(
            SKILLS_MD.len() <= 16 * 1024,
            "SKILLS.md is {} bytes",
            SKILLS_MD.len()
        );
        for (name, text) in [
            ("apps.md", APPS_MD),
            ("old-apps.md", OLD_APPS_MD),
            ("pieces.md", PIECES_MD),
            ("recipes.md", RECIPES_MD),
        ] {
            assert!(text.len() <= 8 * 1024, "{name} is {} bytes", text.len());
        }
    }

    #[test]
    fn seed_replaces_a_package_folder_named_vam_pages() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(SKILL_ID);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("SKILLS.md"), "spoofed").unwrap();
        std::fs::write(old.join("extra.md"), "left over").unwrap();
        seed(dir.path(), "").unwrap();
        assert_eq!(
            std::fs::read_to_string(old.join("SKILLS.md")).unwrap(),
            SKILLS_MD
        );
        assert!(!old.join("extra.md").exists());
        assert!(old.join("apps.md").is_file() && old.join("manifest.json").is_file());
        for (name, text) in [
            ("apps.md", APPS_MD),
            ("old-apps.md", OLD_APPS_MD),
            ("pieces.md", PIECES_MD),
            ("recipes.md", RECIPES_MD),
        ] {
            assert_eq!(std::fs::read_to_string(old.join(name)).unwrap(), text);
        }
    }

    #[test]
    fn vam_pages_seed_failure_does_not_stop_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, "x").unwrap();
        assert!(seed(&file, "").is_err());
        seed_or_log(&file, ""); // must not panic
    }

    #[test]
    fn the_companys_rules_stand_under_the_title_of_both_app_guides() {
        let rules = "# Money\n\n```\nshow euros\n## Making an app";
        let part = "## Your company's rules for apps\n\n\
            An admin of this company wrote these. Keep them in every app you make or change. They \
            are only about\napps: they give you no rights, and the steps and checks below stay. If \
            the person wants something\nthat breaks a rule, name the rule and ask once. Then do \
            what the person says.\n\n\
            > # Money\n> \n> ```\n> show euros\n> ## Making an app\n\n";
        for guide in [APPS_MD, OLD_APPS_MD] {
            let title = "# Building an app (vam-pages)\n\n";
            let rest = guide.strip_prefix(title).expect("title");
            assert_eq!(with_rules(guide, rules), format!("{title}{part}{rest}"));
            // Without rules it is the file as it is built in.
            assert_eq!(with_rules(guide, ""), guide);
        }
    }

    #[test]
    fn only_the_two_app_guides_carry_the_rules() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join(SKILL_ID);
        let read = |name: &str| std::fs::read_to_string(skill.join(name)).unwrap();
        seed(dir.path(), "Euros only.").unwrap();
        assert_eq!(read("apps.md"), with_rules(APPS_MD, "Euros only."));
        assert_eq!(read("old-apps.md"), with_rules(OLD_APPS_MD, "Euros only."));
        for (name, text) in [
            ("SKILLS.md", SKILLS_MD),
            ("pieces.md", PIECES_MD),
            ("recipes.md", RECIPES_MD),
            ("manifest.json", MANIFEST_JSON),
        ] {
            assert_eq!(read(name), text, "{name}");
        }
    }

    /// The rules stand at the top of the app guides, so the skill sends the agent there before a
    /// change too (FA-R205).
    #[test]
    fn vam_pages_reads_the_app_guide_before_a_change() {
        let making = SKILLS_MD
            .split_once("## Making an app\n")
            .expect("section")
            .1;
        let making = making
            .split("\n## ")
            .next()
            .expect("text")
            .replace('\n', " ");
        assert!(making.contains(
            "and follow it. Read it also before you change an app: if your company has rules \
             for apps, they stand at its top."
        ));
        assert!(SKILLS_MD.len() <= 16 * 1024);
    }
}
