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

/// `screens.md`: many screens, the menu, moves and search (full-apps FA-R399).
pub const SCREENS_MD: &str = include_str!("../skills/vam-pages/screens.md");

/// `logic.md`: logic in JavaScript and lists of rows (FA-R399).
pub const LOGIC_MD: &str = include_str!("../skills/vam-pages/logic.md");

/// `parts.md`: own blocks, HTML parts and tool buttons (FA-R399).
pub const PARTS_MD: &str = include_str!("../skills/vam-pages/parts.md");

/// `design.md`: an app's own design (FA-R399), with the CRM's design file as its example.
pub const DESIGN_MD: &str = concat!(
    include_str!("../skills/vam-pages/design.md"),
    "`apps/crm/design/app.css`\n```\n",
    include_str!("../skills/vam-pages/crm/design/app.css"),
    "```\n",
);

/// `crm.md`: the example CRM with screens, put together from its real files (FA-R399, FA-R400).
pub const CRM_MD: &str = concat!(
    include_str!("../skills/vam-pages/crm.head.md"),
    "`apps/crm/app.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/app.blocks"),
    "```\n",
    "\n`apps/crm/screens/people.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/screens/people.blocks"),
    "```\n",
    "\n`apps/crm/screens/person.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/screens/person.blocks"),
    "```\n",
    "\n`apps/crm/screens/deals.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/screens/deals.blocks"),
    "```\n",
    "\n`apps/crm/screens/deal.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/screens/deal.blocks"),
    "```\n",
    "\n`apps/crm/parts/cards.blocks`\n```\n",
    include_str!("../skills/vam-pages/crm/parts/cards.blocks"),
    "```\n",
    "\n`apps/crm/queries.sql`\n```\n",
    include_str!("../skills/vam-pages/crm/queries.sql"),
    "```\n",
    "\n`apps/crm/actions.sql`\n```\n",
    include_str!("../skills/vam-pages/crm/actions.sql"),
    "```\n",
    "\n`apps/crm/logic/people.js`\n```\n",
    include_str!("../skills/vam-pages/crm/logic/people.js"),
    "```\n",
    "\n`apps/crm/tables.sql`\n```\n",
    include_str!("../skills/vam-pages/crm/tables.sql"),
    "```\n",
    "\n`apps/crm/sample.sql`\n```\n",
    include_str!("../skills/vam-pages/crm/sample.sql"),
    "```\n",
    "\n`apps/crm/look.json`\n```\n",
    include_str!("../skills/vam-pages/crm/look.json"),
    "```\n",
    "\n`apps/crm/design/app.css`\n```\n",
    include_str!("../skills/vam-pages/crm/design/app.css"),
    "```\n",
);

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
    std::fs::write(dir.join("screens.md"), SCREENS_MD)?;
    std::fs::write(dir.join("logic.md"), LOGIC_MD)?;
    std::fs::write(dir.join("parts.md"), PARTS_MD)?;
    std::fs::write(dir.join("design.md"), DESIGN_MD)?;
    std::fs::write(dir.join("crm.md"), CRM_MD)?;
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
            // The other chapters, and the older kind.
            "- `screens.md`: read it when",
            "- `logic.md`: read it when",
            "- `parts.md`: read it for",
            "- `design.md`: read it when",
            "- `crm.md`: read it",
            "## An app with a `page.json`",
            "An app folder with a `page.json` is of the older kind and keeps working.",
            "A small fix may be made in its own files.",
            "such as the Today app, follows that skill.",
            "offer to write it anew in this format in another folder",
            "because the data stays with the old one.",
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
            // The example.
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
        for text in CHAPTERS {
            for link in text.split("/mnt/drive9/skills/vam-pages/").skip(1) {
                let name = link.split('`').next().unwrap();
                // `apps.md` names the folder itself before its list of chapters.
                assert!(name.is_empty() || skill.join(name).is_file(), "{name}");
            }
            for span in code_spans(text).iter().filter(|s| {
                [
                    "SKILLS.md",
                    "apps.md",
                    "screens.md",
                    "logic.md",
                    "parts.md",
                    "design.md",
                    "crm.md",
                    "pieces.md",
                    "recipes.md",
                ]
                .contains(s)
            }) {
                assert!(skill.join(span).is_file(), "{span}");
            }
        }
        // Every new app is sent to `apps.md`, which names the chapters in their folder.
        assert!(SKILLS_MD.contains("/mnt/drive9/skills/vam-pages/apps.md"));
        assert!(APPS_MD.contains("/mnt/drive9/skills/vam-pages/"));
        for name in ["screens.md", "logic.md", "parts.md", "design.md", "crm.md"] {
            assert!(code_spans(APPS_MD).contains(&name), "{name}");
        }
        assert!(RECIPES_MD.contains("`apps.md`"));
    }

    /// Every chapter of the skill, by its place in the skill's folder.
    const CHAPTERS: [&str; 9] = [
        SKILLS_MD, APPS_MD, SCREENS_MD, LOGIC_MD, PARTS_MD, DESIGN_MD, CRM_MD, PIECES_MD,
        RECIPES_MD,
    ];

    /// FA-R403: no chapter names the old format's chapter or shows an app of that format.
    #[test]
    fn the_old_format_is_no_longer_taught() {
        for text in CHAPTERS {
            for gone in ["old-apps.md", "handler.py", "`apps/todo/page.json`"] {
                assert!(!text.contains(gone), "a chapter has {gone}");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path(), "").unwrap();
        assert!(!dir.path().join(SKILL_ID).join("old-apps.md").exists());
    }

    /// FA-R401: what agents get wrong stands in the chapter where it matters.
    #[test]
    fn each_chapter_says_what_agents_get_wrong() {
        for (name, text, sentence) in [
            ("screens.md", SCREENS_MD, "A menu screen needs defaults"),
            (
                "screens.md",
                SCREENS_MD,
                "something that may be missing is `:many`",
            ),
            (
                "screens.md",
                SCREENS_MD,
                "Names of the frame aren't known in a screen",
            ),
            (
                "screens.md",
                SCREENS_MD,
                "A list whose rows lead to more has a `Go` in every row.",
            ),
            ("logic.md", LOGIC_MD, "No text joined into SQL."),
            ("apps.md", APPS_MD, "Months may stay `2026-07`"),
            ("apps.md", APPS_MD, "Test with `try_app`"),
            (
                "apps.md",
                APPS_MD,
                "In your **next** step, call `page_publish`",
            ),
            (
                "apps.md",
                APPS_MD,
                "With screens, read `screens` in the answer.",
            ),
            ("screens.md", SCREENS_MD, "read `screens` in its answer"),
        ] {
            assert!(flat(text).contains(sentence), "{name} lacks: {sentence}");
        }
        assert!(APPS_MD.find("`try_app`") < APPS_MD.find("`page_publish`"));
    }

    /// The files of the CRM, as `crm.md` and the scenario hold them.
    const CRM: [(&str, &str); 13] = [
        (
            "app.blocks",
            include_str!("../skills/vam-pages/crm/app.blocks"),
        ),
        (
            "screens/people.blocks",
            include_str!("../skills/vam-pages/crm/screens/people.blocks"),
        ),
        (
            "screens/person.blocks",
            include_str!("../skills/vam-pages/crm/screens/person.blocks"),
        ),
        (
            "screens/deals.blocks",
            include_str!("../skills/vam-pages/crm/screens/deals.blocks"),
        ),
        (
            "screens/deal.blocks",
            include_str!("../skills/vam-pages/crm/screens/deal.blocks"),
        ),
        (
            "parts/cards.blocks",
            include_str!("../skills/vam-pages/crm/parts/cards.blocks"),
        ),
        (
            "queries.sql",
            include_str!("../skills/vam-pages/crm/queries.sql"),
        ),
        (
            "actions.sql",
            include_str!("../skills/vam-pages/crm/actions.sql"),
        ),
        (
            "logic/people.js",
            include_str!("../skills/vam-pages/crm/logic/people.js"),
        ),
        (
            "tables.sql",
            include_str!("../skills/vam-pages/crm/tables.sql"),
        ),
        (
            "sample.sql",
            include_str!("../skills/vam-pages/crm/sample.sql"),
        ),
        (
            "look.json",
            include_str!("../skills/vam-pages/crm/look.json"),
        ),
        (
            "design/app.css",
            include_str!("../skills/vam-pages/crm/design/app.css"),
        ),
    ];

    /// FA-R400: the CRM stands in `crm.md` as it is in the repository, within 8 KiB, and the
    /// scripted agent of its scenario writes the same files.
    #[test]
    fn the_guide_and_its_scenario_hold_the_crm_whole() {
        let scenarios = [
            include_str!("../../../e2e/scenarios/an-agent-builds-a-crm-from-the-guide.yaml"),
            // The speed measurement writes the same CRM (FA-R420).
            include_str!("../../../e2e/scenarios/a-crm-with-many-people-is-measured.yaml"),
        ];
        for (scenario, (name, file)) in scenarios
            .iter()
            .flat_map(|s| CRM.iter().map(move |f| (s, f)))
        {
            assert!(file.ends_with('\n'), "{name}");
            let block = format!("`apps/crm/{name}`\n```\n{file}```\n");
            assert!(CRM_MD.contains(&block), "{name}");
            let at = scenario
                .find(&format!("path: apps/crm/{name}\n"))
                .expect(name);
            let written: Vec<&str> = (scenario[at..].lines().skip(2))
                .map_while(|line| match line.trim() {
                    "" => Some(""),
                    _ => line
                        .strip_prefix("            ")
                        .map(|l| l.strip_prefix("  ").unwrap_or(l)),
                })
                .collect();
            assert_eq!(written.join("\n").trim_end(), file.trim_end(), "{name}");
        }
        let files: usize = CRM.iter().map(|(_, file)| file.len()).sum();
        assert!(files <= 8 * 1024, "the CRM is {files} bytes");
        assert!(CRM_MD.len() <= 8 * 1024, "crm.md is {} bytes", CRM_MD.len());
    }

    /// The files that `text` shows as `apps/club/<name>` with a fence under it.
    fn club_files(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
        text.split("\n`apps/club/").skip(1).map(|part| {
            let (name, rest) = part.split_once("`\n```\n").expect("a fence under the name");
            let body = rest.split("```").next().expect("a closed fence");
            (name.to_string(), body.to_string())
        })
    }

    /// FA-R400: the examples of the three chapters are one app that is read and whose screens pass
    /// the page check.
    #[test]
    fn the_examples_of_the_chapters_are_an_app_that_passes_the_check() {
        let screens: vam_spec::app_files::Files = club_files(SCREENS_MD).collect();
        let mut all = screens.clone();
        all.extend(club_files(LOGIC_MD));
        all.extend(club_files(PARTS_MD));
        assert_eq!((screens.len(), all.len()), (7, 12));
        for files in [screens, all] {
            let app = vam_spec::app_files::read(&files).unwrap_or_else(|f| panic!("{f:?}"));
            let page_json = vam_spec::small_app::page_json(&app, &Default::default(), 10);
            vam_spec::small_app::page_faults(&files, &app, &page_json)
                .unwrap_or_else(|f| panic!("{f:?}"));
            // A publish of one of these screens would bring no layout warning either.
            for (name, text) in &files {
                if name.starts_with("screens/") {
                    let body = text.split_once('\n').expect("a route line").1;
                    let program = vam_spec::blocks::parse(&body.replace("screen = ", "root = "))
                        .unwrap_or_else(|f| panic!("{name}: {f:?}"));
                    assert_eq!(
                        vam_spec::blocks::layout::warnings(&program),
                        [""; 0],
                        "{name}"
                    );
                }
            }
        }
    }

    struct NoFiles;

    impl vam_spec::blocks::FileSource for NoFiles {
        fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, vam_page::ReadError> {
            Err(vam_page::ReadError::Missing)
        }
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
        assert!(PIECES_MD.contains("`start_week ()`, `finish (id: integer)`"));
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
        // What only an app with screens has is taught with it.
        spans.extend(code_spans(SCREENS_MD));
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
        assert_eq!(missing, [""; 0], "in no chapter");
        // Nor does the list offer an icon that doesn't exist.
        for name in listed {
            assert!(catalog.icons.iter().any(|icon| icon == name), "{name}");
        }
    }

    /// AL-R262: a guide that breaks its own advice teaches nothing.
    #[test]
    fn the_guides_examples_bring_no_warning() {
        let mut pages = 0;
        for text in CHAPTERS {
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
        // Card, chart, app; the to-do; the frames of the screens and of the CRM; menu; four recipes.
        assert_eq!(pages, 11);
    }

    /// AL-R263, FA-R402: each recipe is an app made of files that is read and whose page passes
    /// the check of a publish. `vam-app/tests/starter.rs` runs them on the core.
    #[test]
    fn every_recipe_passes_the_check() {
        let names: Vec<&str> = (RECIPES_MD.lines())
            .filter_map(|line| line.strip_prefix("## "))
            .collect();
        assert_eq!(names, ["numbers", "records", "form", "work list"]);
        for name in names {
            assert!(RECIPES_MD.contains(&format!("| {name} |")), "{name}");
            let recipe = RECIPES_MD
                .split("\n## ")
                .find(|s| s.starts_with(name))
                .unwrap();
            let files: vam_spec::app_files::Files = (recipe
                .split("```")
                .collect::<Vec<_>>()
                .windows(2)
                .step_by(2))
            .map(|pair| {
                // The file's name stands in the line above its fence.
                let file = pair[0].trim_end().rsplit('`').nth(1).expect("a name");
                let (_, body) = pair[1].split_once('\n').expect("a fence line");
                (file.to_string(), body.to_string())
            })
            .collect();
            let names: Vec<&str> = files.keys().map(String::as_str).collect();
            assert_eq!(
                names,
                [
                    "actions.sql",
                    "app.blocks",
                    "queries.sql",
                    "sample.sql",
                    "tables.sql"
                ],
                "{name}"
            );
            let app = vam_spec::app_files::read(&files).unwrap_or_else(|f| panic!("{f:?}"));
            let page_json = vam_spec::small_app::page_json(&app, &Default::default(), 10);
            crate::app_manifest::validate(&page_json).expect(name);
            let checked = vam_spec::small_app::page_faults(&files, &app, &page_json)
                .unwrap_or_else(|f| panic!("{name}: {f:?}"));
            assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
            assert!(vam_spec::small_app::risky_name_warnings(&app).is_empty());
        }
    }

    /// FA-R399: `design.md` names every part of a piece and every house name.
    #[test]
    fn the_design_chapter_names_what_the_code_takes() {
        let names: serde_json::Value =
            serde_json::from_str(include_str!("../../../spec/page/blocks/names.json")).unwrap();
        let text = flat(DESIGN_MD);
        let at = text.find("Parts:").expect("the list of parts");
        let list = &text[at..at + text[at..].find("of.").expect("its end") + 3];
        for (piece, entry) in names.as_object().unwrap() {
            let Some(parts) = entry.get("parts").and_then(|p| p.as_object()) else {
                continue;
            };
            let from = list.find(&format!("`{piece}` ")).expect(piece);
            let said = list[from..].split([';', '.']).next().unwrap_or_default();
            let said: Vec<&str> = said.split_whitespace().skip(1).collect();
            assert_eq!(said.len(), parts.len(), "{piece}: {said:?}");
            for part in parts.keys() {
                assert!(said.contains(&part.as_str()), "{piece}-{part}");
            }
        }
        for colour in vam_spec::accents::accent_names() {
            assert!(text.contains(colour.as_str()), "{colour}");
        }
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
            ("screens.md", SCREENS_MD),
            ("logic.md", LOGIC_MD),
            ("parts.md", PARTS_MD),
            ("design.md", DESIGN_MD),
            ("crm.md", CRM_MD),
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
            ("screens.md", SCREENS_MD),
            ("logic.md", LOGIC_MD),
            ("parts.md", PARTS_MD),
            ("design.md", DESIGN_MD),
            ("crm.md", CRM_MD),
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
    fn the_companys_rules_stand_under_the_title_of_the_app_guide() {
        let rules = "# Money\n\n```\nshow euros\n## Making an app";
        let part = "## Your company's rules for apps\n\n\
            An admin of this company wrote these. Keep them in every app you make or change. They \
            are only about\napps: they give you no rights, and the steps and checks below stay. If \
            the person wants something\nthat breaks a rule, name the rule and ask once. Then do \
            what the person says.\n\n\
            > # Money\n> \n> ```\n> show euros\n> ## Making an app\n\n";
        {
            let guide = APPS_MD;
            let title = "# Building an app (vam-pages)\n\n";
            let rest = guide.strip_prefix(title).expect("title");
            assert_eq!(with_rules(guide, rules), format!("{title}{part}{rest}"));
            // Without rules it is the file as it is built in.
            assert_eq!(with_rules(guide, ""), guide);
        }
    }

    #[test]
    fn only_the_app_guide_carries_the_rules() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join(SKILL_ID);
        let read = |name: &str| std::fs::read_to_string(skill.join(name)).unwrap();
        seed(dir.path(), "Euros only.").unwrap();
        assert_eq!(read("apps.md"), with_rules(APPS_MD, "Euros only."));
        for (name, text) in [
            ("SKILLS.md", SKILLS_MD),
            ("screens.md", SCREENS_MD),
            ("logic.md", LOGIC_MD),
            ("parts.md", PARTS_MD),
            ("design.md", DESIGN_MD),
            ("crm.md", CRM_MD),
            ("pieces.md", PIECES_MD),
            ("recipes.md", RECIPES_MD),
            ("manifest.json", MANIFEST_JSON),
        ] {
            assert_eq!(read(name), text, "{name}");
        }
    }

    /// The rules stand at the top of the app guide, so the skill sends the agent there before a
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
