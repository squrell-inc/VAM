//! The descriptions of 12 of VAM's own tools (TU2): when to use each one, when not to, and what
//! to use instead.
//!
//! A sentence that sends the agent to another tool is a pointer. It is kept apart from the rest,
//! with the tool it needs, so [`settle`] can leave it out of a run that lacks that tool without
//! ever searching the text: an agent's or a person's name that spells a tool is never cut. The
//! words depend only on the tools the host advertised and the task's own agents and people, so
//! they stay the same for the whole run.

use vam_spec::v1::tool_spec::ExecutionProvider;
use vam_spec::v1::ToolSpec;

use crate::skills::{MentionedPerson, OfferedAgent};

/// What a pointer needs before it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// VAM's own tool of this name is offered.
    Tool(&'static str),
    /// `memory` is offered and can look up agents.
    MemoryAgents,
}

/// One piece of a description. The pieces that are kept are joined with one space.
#[derive(Debug, Clone, Copy)]
enum Part {
    Say(&'static str),
    Point(Need, &'static str),
}

use Need::{MemoryAgents, Tool};
use Part::{Point, Say};

const STEP_POINTER: Part = Point(
    Tool("todo_write"),
    "For a step of your to-do list, pass its id as `step`.",
);

/// The pointer after the agents of `delegate_run`.
const FIND_AGENTS_POINTER: Part = Point(
    MemoryAgents,
    "This list is a hint: find others with memory.",
);

const READ_FILE: &[Part] = &[Say(
    "Read a file in the workspace, or a skill's file. For something kept in a connected service, use that service's tools. `offset` (first line, from 1) and `limit` read part of a text file. A PDF, Word, PowerPoint or spreadsheet file gives a short outline first; then `pages` (\"7\" or \"3-9\", at most 20) or `sheet` with `range` (\"A1:H40\", at most 50 rows) reads the content.",
)];

const EDIT_FILE: &[Part] = &[
    Say("Change part of a text file in the workspace: `old_string` is replaced by `new_string`. Read the file first and copy `old_string` exactly, spaces and line breaks included, with enough around it to match one place only. Set `replace_all` to change every match."),
    Point(
        Tool("write_file"),
        "For a new file or a full rewrite, use write_file.",
    ),
];

const DELETE_FILE: &[Part] = &[Say(
    "Delete one file in the workspace. It can't be undone, so delete only what the task needs gone. It doesn't delete folders, or anything in a connected service.",
)];

const GLOB: &[Part] = &[
    Say("Find files in the workspace by name, such as `**/*.md`, newest first, at most 200. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/."),
    Point(Tool("grep"), "To search inside files, use grep."),
    Say("It doesn't look in connected services."),
];

const GREP: &[Part] = &[
    Say("Search the text inside workspace files with a regular expression. Answers `file:line:text`, at most 200 lines. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/."),
    Point(Tool("glob"), "To find a file by name, use glob."),
    Say("It skips PDFs and Office files, and doesn't look in connected services."),
];

const RUN: &[Part] = &[
    Say("Run a shell command (sh) in the workspace folder. Each call is a new shell, so `cd` and variables don't carry over. Use it to run scripts, tests and command-line tools."),
    Point(
        Tool("write_file"),
        "To write a file use write_file, not a heredoc or echo.",
    ),
    Say("For something kept in a connected service, use that service's tools."),
];

const LOAD_SKILL: &[Part] = &[Say(
    "Load a skill from the list in your instructions, by its id. You get its instructions and its tools. Load it when the request matches what the skill is for, before you try another way.",
)];

const POST_MESSAGE: &[Part] = &[Say(
    "Post a short progress note to the person's chat while you work on something long. Plain text, at most 4096 bytes. It isn't your final answer, doesn't end the task, and can't reach anyone else.",
)];

const PAGE_PUBLISH: &[Part] = &[
    Point(
        Tool("load_skill"),
        "Load the `vam-pages` skill before you write a card, document, deck or app.",
    ),
    Say("This tool publishes a page you wrote in the workspace, so the person can open it again: a `card` (a small summary), a `document`, a `deck` (slides) or an `app`. Use it for something to keep, look at or use. For a short answer, just reply. Save the file in one step and publish in the next. `path` is the HTML file of a document or deck (the images and fonts it names go along), a card's `page.blocks`, or an app's `page.json` (its page, handler and files go along) or `apps/<name>/app.blocks` (the files of its folder go along, also `screens/`, `parts/`, `queries/`, `actions/` and `logic/*.js`, 100 files at most, without `data/`). Such an app can have many screens, one file each in `screens/`, and its own look in `design/app.css` and `look.json`. To change tables, add a `changes/` file (new column last); published ones can't change. `title` is 1 to 120 characters. `size` is columns by rows on the dashboard, for a card or an app. `refresh` is a note, up to 1000 characters, on how to refresh it. `show` (default true) posts it in chat. The same path again adds a new version. Only the person can share it with others."),
    Point(
        Tool("try_app"),
        "Test an app with try_app before you publish it.",
    ),
    Point(
        Tool("use_app"),
        "To work with an app that is already published here, use use_app.",
    ),
];

const DELEGATE_RUN: &[Part] = &[
    Say("Hand a job to another agent. Use it when that agent has the skills or connections the job needs and you don't."),
    Point(
        Tool("background_start"),
        "For a long job you could do yourself, use background_start.",
    ),
    Point(Tool("ask_person"), "To ask a colleague, use ask_person."),
    Say("It works in its own Space, as the person, and sees only your `message`, plus the earlier thread if you pass `threadId`, so put everything in it. Its result comes back here later as a report. The person may be asked to approve."),
    STEP_POINTER,
    Say("After it answers, end your turn."),
];

const BACKGROUND_START: &[Part] = &[
    Say("Start a long or side job in the background while you carry on here. It runs on a hidden copy of this Space's saved files and sees only your `message`. Nothing changes here until the person reviews the result and applies it."),
    Point(
        Tool("delegate_run"),
        "For a job that needs another agent's skills or connections, use delegate_run.",
    ),
    Say("The person approves the start. Don't wait for it."),
    STEP_POINTER,
    Say("It can't start or hand over other jobs."),
];

const ASK_PERSON: &[Part] = &[
    Say("Ask a colleague the person tagged in this task. Use it when only that colleague knows or can decide."),
    Point(
        Tool("ask_user"),
        "To ask the person you work for, use ask_user.",
    ),
    Say("Only tagged people can be asked: their user id is in the `[vam: mentioned ...]` line. The person approves the exact text first, then the colleague gets it in their own assistant. The answer comes later, not now."),
    STEP_POINTER,
    Say("After it answers, end your turn."),
];

/// The tools this module describes.
const THE_TWELVE: [&str; 12] = [
    "read_file",
    "edit_file",
    "delete_file",
    "glob",
    "grep",
    "run",
    "load_skill",
    "post_message",
    "page_publish",
    "delegate_run",
    "background_start",
    "ask_person",
];

fn parts(tool: &str) -> Option<&'static [Part]> {
    Some(match tool {
        "read_file" => READ_FILE,
        "edit_file" => EDIT_FILE,
        "delete_file" => DELETE_FILE,
        "glob" => GLOB,
        "grep" => GREP,
        "run" => RUN,
        "load_skill" => LOAD_SKILL,
        "post_message" => POST_MESSAGE,
        "page_publish" => PAGE_PUBLISH,
        "delegate_run" => DELEGATE_RUN,
        "background_start" => BACKGROUND_START,
        "ask_person" => ASK_PERSON,
        _ => return None,
    })
}

/// The `parts` whose needs hold, joined with one space.
fn join(parts: &[Part], holds: &dyn Fn(Need) -> bool) -> String {
    let kept: Vec<&str> = parts
        .iter()
        .filter_map(|part| match part {
            Say(text) => Some(*text),
            Point(need, text) => holds(*need).then_some(*text),
        })
        .collect();
    kept.join(" ")
}

/// The full text of one of the 12 tools for a run where `holds` says which needs are met;
/// `None` for every other tool. `delegate_run` and `ask_person` end with `agents` or `people`.
fn describe(
    tool: &str,
    agents: &[OfferedAgent],
    people: &[MentionedPerson],
    holds: &dyn Fn(Need) -> bool,
) -> Option<String> {
    let mut text = join(parts(tool)?, holds);
    match tool {
        "delegate_run" => {
            text.push_str(&crate::skills::agents_text(agents));
            let hint = join(&[FIND_AGENTS_POINTER], holds);
            if !hint.is_empty() {
                text.push(' ');
                text.push_str(&hint);
            }
        }
        "ask_person" => text.push_str(&crate::skills::people_text(people)),
        _ => {}
    }
    Some(text)
}

/// The text with every pointer, for a spec that is not in a run's tool list yet. [`settle`] puts
/// the run's own text in its place. Empty for a tool that is not one of the 12.
pub fn full(tool: &str, agents: &[OfferedAgent], people: &[MentionedPerson]) -> String {
    describe(tool, agents, people, &|_| true).unwrap_or_default()
}

/// Whether `spec` has the provider VAM gives its own tool of that name.
fn has_own_provider(spec: &ToolSpec) -> bool {
    match &spec.execution_provider {
        Some(ExecutionProvider::Builtin(_)) => true,
        Some(ExecutionProvider::HostExec(host)) => host.adapter_id == spec.name,
        _ => false,
    }
}

/// Where VAM's own tool `name` is in `tools`. Its own tools come before the skills' in every
/// list (`boot_candidate_tools`), so a later tool of the same name is a skill's.
fn own(tools: &[ToolSpec], name: &str) -> Option<usize> {
    tools
        .iter()
        .position(|t| t.name == name)
        .filter(|at| has_own_provider(&tools[*at]))
}

/// Whether VAM's own tool `name` is in `tools`.
pub fn offers(tools: &[ToolSpec], name: &str) -> bool {
    own(tools, name).is_some()
}

/// The current task's tools that are offered only for apps (run input `app_tools_only`). Set at
/// each task start, also to nothing: a warm machine serves one run after another.
static APP_TOOLS_ONLY: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// The names in the host's `app_tools_only` input. A missing or bad value is none.
pub fn app_tools_only_from_inputs(inputs: Option<&prost_types::Struct>) -> Vec<String> {
    let value = inputs.and_then(|s| s.fields.get(vam_spec::small_app::APP_TOOLS_ONLY_INPUT));
    match value.and_then(|v| v.kind.as_ref()) {
        Some(prost_types::value::Kind::StringValue(text)) => {
            serde_json::from_str(text).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Remember the task's tools that are only for apps.
pub fn set_app_tools_only(names: Vec<String>) {
    if let Ok(mut slot) = APP_TOOLS_ONLY.write() {
        *slot = names;
    }
}

pub(crate) fn current_app_tools_only() -> Vec<String> {
    APP_TOOLS_ONLY
        .read()
        .map(|names| names.clone())
        .unwrap_or_default()
}

/// What the text of a tool that is offered only for apps ends with (FA-R131). The five file
/// tools share one sentence.
fn app_only_sentence(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "read_file" | "write_file" | "edit_file" | "delete_file" | "glob" => {
            "Here it works only on the files of apps, in apps/."
        }
        "page_publish" => "Here it publishes only apps made of files (app.blocks).",
        "load_skill" => "Here it loads only `vam-pages`.",
        _ => return None,
    })
}

/// Gives each of the 12 tools in `tools`, the run's offered list, the text for that list: a
/// pointer stays only when the tool it names is in the list too (TU-R203). A tool in
/// `apps_only` also ends with the sentence that says so (FA-R131). Nothing else changes.
pub fn settle(
    tools: &mut [ToolSpec],
    agents: &[OfferedAgent],
    people: &[MentionedPerson],
    apps_only: &[String],
) {
    let memory_agents = crate::memory::kinds_in_tools(tools).contains(&crate::memory::Kind::Agents);
    let texts: Vec<(usize, String)> = {
        let holds = |need: Need| match need {
            Tool(name) => offers(tools, name),
            MemoryAgents => memory_agents,
        };
        THE_TWELVE
            .iter()
            .filter_map(|name| Some((own(tools, name)?, describe(name, agents, people, &holds)?)))
            .collect()
    };
    for (at, text) in texts {
        tools[at].description = text;
    }
    for name in apps_only {
        let Some((at, sentence)) = own(tools, name).zip(app_only_sentence(name)) else {
            continue;
        };
        // A tool outside the 12 keeps its candidate's text, which may be settled already.
        let text = &mut tools[at].description;
        if !text.ends_with(sentence) {
            text.push(' ');
            text.push_str(sentence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The approved texts (design/tool-use-part-2.md with TU-R201 and TU-R207), every tool offered
    /// and no agent or tagged person.
    const TEXTS: [(&str, &str); 12] = [
        (
            "read_file",
            r#"Read a file in the workspace, or a skill's file. For something kept in a connected service, use that service's tools. `offset` (first line, from 1) and `limit` read part of a text file. A PDF, Word, PowerPoint or spreadsheet file gives a short outline first; then `pages` ("7" or "3-9", at most 20) or `sheet` with `range` ("A1:H40", at most 50 rows) reads the content."#,
        ),
        (
            "edit_file",
            r#"Change part of a text file in the workspace: `old_string` is replaced by `new_string`. Read the file first and copy `old_string` exactly, spaces and line breaks included, with enough around it to match one place only. Set `replace_all` to change every match. For a new file or a full rewrite, use write_file."#,
        ),
        (
            "delete_file",
            r#"Delete one file in the workspace. It can't be undone, so delete only what the task needs gone. It doesn't delete folders, or anything in a connected service."#,
        ),
        (
            "glob",
            r#"Find files in the workspace by name, such as `**/*.md`, newest first, at most 200. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/. To search inside files, use grep. It doesn't look in connected services."#,
        ),
        (
            "grep",
            r#"Search the text inside workspace files with a regular expression. Answers `file:line:text`, at most 200 lines. Set `path` to look in one folder, or in a skill under /mnt/drive9/skills/. To find a file by name, use glob. It skips PDFs and Office files, and doesn't look in connected services."#,
        ),
        (
            "run",
            r#"Run a shell command (sh) in the workspace folder. Each call is a new shell, so `cd` and variables don't carry over. Use it to run scripts, tests and command-line tools. To write a file use write_file, not a heredoc or echo. For something kept in a connected service, use that service's tools."#,
        ),
        (
            "load_skill",
            r#"Load a skill from the list in your instructions, by its id. You get its instructions and its tools. Load it when the request matches what the skill is for, before you try another way."#,
        ),
        (
            "post_message",
            r#"Post a short progress note to the person's chat while you work on something long. Plain text, at most 4096 bytes. It isn't your final answer, doesn't end the task, and can't reach anyone else."#,
        ),
        (
            "page_publish",
            r#"Load the `vam-pages` skill before you write a card, document, deck or app. This tool publishes a page you wrote in the workspace, so the person can open it again: a `card` (a small summary), a `document`, a `deck` (slides) or an `app`. Use it for something to keep, look at or use. For a short answer, just reply. Save the file in one step and publish in the next. `path` is the HTML file of a document or deck (the images and fonts it names go along), a card's `page.blocks`, or an app's `page.json` (its page, handler and files go along) or `apps/<name>/app.blocks` (the files of its folder go along, also `screens/`, `parts/`, `queries/`, `actions/` and `logic/*.js`, 100 files at most, without `data/`). Such an app can have many screens, one file each in `screens/`, and its own look in `design/app.css` and `look.json`. To change tables, add a `changes/` file (new column last); published ones can't change. `title` is 1 to 120 characters. `size` is columns by rows on the dashboard, for a card or an app. `refresh` is a note, up to 1000 characters, on how to refresh it. `show` (default true) posts it in chat. The same path again adds a new version. Only the person can share it with others. Test an app with try_app before you publish it. To work with an app that is already published here, use use_app."#,
        ),
        (
            "delegate_run",
            r#"Hand a job to another agent. Use it when that agent has the skills or connections the job needs and you don't. For a long job you could do yourself, use background_start. To ask a colleague, use ask_person. It works in its own Space, as the person, and sees only your `message`, plus the earlier thread if you pass `threadId`, so put everything in it. Its result comes back here later as a report. The person may be asked to approve. For a step of your to-do list, pass its id as `step`. After it answers, end your turn."#,
        ),
        (
            "background_start",
            r#"Start a long or side job in the background while you carry on here. It runs on a hidden copy of this Space's saved files and sees only your `message`. Nothing changes here until the person reviews the result and applies it. For a job that needs another agent's skills or connections, use delegate_run. The person approves the start. Don't wait for it. For a step of your to-do list, pass its id as `step`. It can't start or hand over other jobs."#,
        ),
        (
            "ask_person",
            r#"Ask a colleague the person tagged in this task. Use it when only that colleague knows or can decide. To ask the person you work for, use ask_user. Only tagged people can be asked: their user id is in the `[vam: mentioned ...]` line. The person approves the exact text first, then the colleague gets it in their own assistant. The answer comes later, not now. For a step of your to-do list, pass its id as `step`. After it answers, end your turn."#,
        ),
    ];

    /// Every pointer of TU-R203: the tool, the sentence and what it needs.
    const POINTERS: [(&str, &str, &str); 15] = [
        (
            "edit_file",
            "For a new file or a full rewrite, use write_file.",
            "write_file",
        ),
        ("glob", "To search inside files, use grep.", "grep"),
        ("grep", "To find a file by name, use glob.", "glob"),
        (
            "run",
            "To write a file use write_file, not a heredoc or echo.",
            "write_file",
        ),
        (
            "page_publish",
            "Load the `vam-pages` skill before you write a card, document, deck or app.",
            "load_skill",
        ),
        (
            "page_publish",
            "Test an app with try_app before you publish it.",
            "try_app",
        ),
        (
            "page_publish",
            "To work with an app that is already published here, use use_app.",
            "use_app",
        ),
        (
            "delegate_run",
            "For a long job you could do yourself, use background_start.",
            "background_start",
        ),
        (
            "delegate_run",
            "To ask a colleague, use ask_person.",
            "ask_person",
        ),
        (
            "delegate_run",
            "This list is a hint: find others with memory.",
            "memory",
        ),
        (
            "delegate_run",
            "For a step of your to-do list, pass its id as `step`.",
            "todo_write",
        ),
        (
            "background_start",
            "For a job that needs another agent's skills or connections, use delegate_run.",
            "delegate_run",
        ),
        (
            "background_start",
            "For a step of your to-do list, pass its id as `step`.",
            "todo_write",
        ),
        (
            "ask_person",
            "To ask the person you work for, use ask_user.",
            "ask_user",
        ),
        (
            "ask_person",
            "For a step of your to-do list, pass its id as `step`.",
            "todo_write",
        ),
    ];

    fn everything() -> Vec<ToolSpec> {
        let mut tools = crate::skills::boot_candidate_tools(&[], "", false);
        tools.extend(crate::memory::tool_spec(&[
            crate::memory::Kind::Run,
            crate::memory::Kind::Agents,
        ]));
        tools
    }

    fn text<'a>(tools: &'a [ToolSpec], name: &str) -> &'a str {
        &tools.iter().find(|t| t.name == name).unwrap().description
    }

    fn agent(label: &str) -> OfferedAgent {
        OfferedAgent {
            urn: "urn:a".into(),
            label: label.into(),
        }
    }

    fn person(label: &str) -> MentionedPerson {
        MentionedPerson {
            user_id: "usr_a".into(),
            label: label.into(),
            username: "ada".into(),
        }
    }

    #[test]
    fn the_twelve_descriptions_say_when_to_use_them() {
        let mut tools = everything();
        settle(&mut tools, &[], &[], &[]);
        for (name, want) in TEXTS {
            let want = if name == "delegate_run" {
                format!("{want} This list is a hint: find others with memory.")
            } else {
                want.to_string()
            };
            assert_eq!(text(&tools, name), want, "{name}");
        }
        assert_eq!(TEXTS.map(|(name, _)| name), THE_TWELVE);
        // The limits the texts state are the ones in the code.
        assert_eq!(vam_spec::outbox::MAX_TEXT_BYTES, 4096);
    }

    #[test]
    fn a_pointer_needs_its_tool() {
        let mut all = everything();
        settle(&mut all, &[agent("Alpha")], &[person("Ada")], &[]);
        for (tool, sentence, need) in POINTERS {
            let with = text(&all, tool);
            assert_eq!(with.matches(sentence).count(), 1, "{tool}: {sentence}");

            let mut fewer: Vec<ToolSpec> = everything()
                .into_iter()
                .filter(|t| t.name != need)
                .collect();
            settle(&mut fewer, &[agent("Alpha")], &[person("Ada")], &[]);
            let without = text(&fewer, tool);
            // Exactly the sentences that need this tool go, and one space with each.
            let mut want = with.to_string();
            for (_, gone, _) in POINTERS.iter().filter(|p| p.0 == tool && p.2 == need) {
                want =
                    want.replacen(&format!(" {gone}"), "", 1)
                        .replacen(&format!("{gone} "), "", 1);
            }
            assert_eq!(without, want, "{tool} without {need}");
            assert!(
                !without.contains("  ") && without.trim() == without,
                "{without}"
            );
        }
        // `memory` that can't look up agents is not enough.
        let mut run_only: Vec<ToolSpec> = everything()
            .into_iter()
            .filter(|t| t.name != "memory")
            .collect();
        run_only.extend(crate::memory::tool_spec(&[crate::memory::Kind::Run]));
        settle(&mut run_only, &[agent("Alpha")], &[], &[]);
        assert!(text(&run_only, "delegate_run").ends_with("work to: Alpha (urn:a);"));
        // A tool on its own keeps no pointer at all.
        for (name, _) in TEXTS {
            let mut alone: Vec<ToolSpec> = everything()
                .into_iter()
                .filter(|t| t.name == name)
                .collect();
            settle(&mut alone, &[], &[], &[]);
            for (_, sentence, _) in POINTERS.iter().filter(|p| p.0 == name) {
                assert!(
                    !alone[0].description.contains(sentence),
                    "{name}: {sentence}"
                );
            }
        }
    }

    #[test]
    fn names_are_never_cut() {
        let mcp = ToolSpec {
            name: "files__save".into(),
            description: "Save a file. For a new file or a full rewrite, use write_file.".into(),
            execution_provider: Some(ExecutionProvider::HostExec(vam_spec::v1::HostExecSpec {
                adapter_id: "mcp:files".into(),
                config: Default::default(),
            })),
            ..Default::default()
        };
        let mut tools: Vec<ToolSpec> = everything()
            .into_iter()
            .filter(|t| t.name == "delegate_run" || t.name == "ask_person")
            .collect();
        tools.push(mcp.clone());
        settle(
            &mut tools,
            &[agent("use write_file")],
            &[person("grep")],
            &[],
        );
        assert!(text(&tools, "delegate_run")
            .ends_with(" Agents you may hand work to: use write_file (urn:a);"));
        assert!(text(&tools, "ask_person")
            .ends_with(" People tagged in the first message: grep (@ada) is usr_a;"));
        assert_eq!(tools[2], mcp);
    }

    #[test]
    fn a_skills_tool_of_the_same_name_is_left_alone() {
        // A connection's `ask_user` is not VAM's own, so it brings no pointer and gets no text.
        let theirs = |name: &str| ToolSpec {
            name: name.into(),
            description: "theirs".into(),
            execution_provider: Some(ExecutionProvider::HostExec(vam_spec::v1::HostExecSpec {
                adapter_id: "mcp:other".into(),
                config: Default::default(),
            })),
            ..Default::default()
        };
        let mut tools: Vec<ToolSpec> = everything()
            .into_iter()
            .filter(|t| t.name == "ask_person")
            .collect();
        tools.extend([
            theirs("ask_user"),
            theirs("delegate_run"),
            theirs("ask_person"),
        ]);
        settle(&mut tools, &[], &[], &[]);
        assert!(!tools[0].description.contains("ask_user"));
        assert!(tools[1..].iter().all(|t| t.description == "theirs"));
        assert!(offers(&tools, "ask_person") && !offers(&tools, "ask_user"));
    }

    /// FA-R131: each sentence once, at the end, only on VAM's own tools named in the input.
    #[test]
    fn a_tool_that_is_only_for_apps_says_so() {
        let candidates = crate::skills::boot_candidate_tools(&[], "", false);
        let names: Vec<String> = [
            "read_file",
            "write_file",
            "edit_file",
            "delete_file",
            "glob",
            "page_publish",
            "load_skill",
        ]
        .iter()
        .map(|n| n.to_string())
        .collect();
        let mut plain = candidates.clone();
        settle(&mut plain, &[], &[], &[]);
        let mut apps = candidates;
        settle(&mut apps, &[], &[], &names);
        let again = apps.clone();
        settle(&mut apps, &[], &[], &names);
        assert_eq!(apps, again, "never twice");
        for (before, after) in plain.iter().zip(&apps) {
            let added = after.description.strip_prefix(&before.description).unwrap();
            if names.contains(&before.name) {
                let sentence = app_only_sentence(&before.name).unwrap();
                assert!(sentence.len() <= 120);
                assert_eq!(added, format!(" {sentence}"), "{}", before.name);
            } else {
                assert_eq!(added, "", "{}", before.name);
            }
        }
        // A skill's tool of the same name is left alone.
        let mut skill = vec![ToolSpec {
            name: "glob".into(),
            description: "Another glob.".into(),
            ..Default::default()
        }];
        settle(&mut skill, &[], &[], &names);
        assert_eq!(skill[0].description, "Another glob.");

        let inputs = vam_spec::harness::json_to_struct(&serde_json::json!({
            "app_tools_only": "[\"glob\"]"
        }));
        assert_eq!(app_tools_only_from_inputs(inputs.as_ref()), ["glob"]);
        assert!(app_tools_only_from_inputs(None).is_empty());
    }

    /// The spec's "Cost": what the eight tools add to a model call. Run with `--nocapture`.
    #[test]
    fn the_size_of_the_eight_app_tools() {
        let mut tools = crate::skills::boot_candidate_tools(&[], "", false);
        let eight = [
            "page_publish",
            "try_app",
            "use_app",
            "read_file",
            "write_file",
            "edit_file",
            "delete_file",
            "glob",
        ];
        let names: Vec<String> = eight.iter().map(|n| n.to_string()).collect();
        tools.retain(|t| eight.contains(&t.name.as_str()) || t.name == "load_skill");
        settle(&mut tools, &[], &[], &names);
        tools.retain(|t| t.name != "load_skill");
        assert_eq!(tools.len(), 8);
        let bytes: usize = tools
            .iter()
            .map(|t| t.name.len() + t.description.len() + t.input_schema_json.len())
            .sum();
        println!("the eight app tools: {bytes} bytes");
        assert!(bytes < 12_000, "{bytes}");
    }
}
