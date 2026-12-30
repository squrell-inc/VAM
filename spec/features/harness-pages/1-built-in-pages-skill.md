---
feature: Harness pages for every agent
code: HP
lane: harness-pages (branch feat/harness-pages)
phase: HP1
status: shipped (2026-12-10, release harness-pages HP1-HP3)
verified_at: 2026-12-10 (VAM #407, merge 31d92ec; CI green, Sonnet spec review PASS 15/15)
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/harness-pages.md (§2 flow, §3 Data row 1, §4 "Built-in skill vam-pages" and "page_publish description", §5, §6 rows 1, 2, 7, §8 HP1, §9 answers 1, 2, 4, 5)
tracker: .cursor/workstreams/harness-pages.md (to be created at breakdown)
new_routes: []
locked_decisions_relied_on:
  - Harness decision 6: the harness never loosens security; Cedar gates every call (page_publish stays decided by `builtin:page_publish`; design §9 answer 5)
  - Harness decision 3: a lever becomes a default only with a benchmark row (the prompt pages section is deferred; design §9 answer 2)
  - Pages approach A-2 and P3 (approved 2026-12-09): pages skill plus rubric, no page_pin tool
  - HB2 (released): load_skill text returns in the tool result, the system prompt is not rewritten
---

# HP1: Built-in pages skill

## Intent

Every agent that may publish pages gets a built-in, text-only skill, `vam-pages`, that says what
to make (reply, card, document, deck or app) and how to write each one, with the full Blocks
reference. vamd writes it into each session's skills folder beside the `hosted-*` skills; the
guest lists it only when the run may call both `page_publish` and `load_skill`. The
`page_publish` description points at it.

## Out of scope

- The `offers` field and the "Refresh every morning" button (HP2); the `pages` memory kind (HP3); the squrell-pa listing change (HP4).
- A pages section in the system prompt, behind a switch or not (deferred, design §9 answer 2).
- Turning `page_publish` or `load_skill` on for agents whose rules don't allow them.
- Any new tool, route, event field, table or column; any change to Blocks, the cleaner or publish checks.
- A host check of numbers, `page_check`, render screenshots.

## Allowed routes

None.

## Requirements

### The skill files

**HP-R1.** THE SYSTEM SHALL build into vamd (at compile time, from files in the repository) a skill `vam-pages` made of `SKILLS.md`, `apps.md` and a `manifest.json` that declares no tools, where `SKILLS.md` has front matter `name: vam-pages` and a one-line `description` that names cards, documents, decks and apps and says to load the skill before writing any of them (the design's catalog line).
Unproven: build content; unit test `vam_pages_skill_files_are_built_in` (new).
Status: met

**HP-R2.** THE SYSTEM SHALL end `SKILLS.md` with the text of `spec/page/blocks/reference.md` exactly as it is in the repository at build time, so the two cannot drift.
Unproven: build content; unit test `vam_pages_carries_the_blocks_reference_verbatim` (new).
Status: met

**HP-R3.** THE SYSTEM SHALL give `SKILLS.md` a "what to make" rubric with these rows: short answer → plain reply; a few numbers or a status to look at again → card; the same when the data changes → card with a `refresh` note; long, to read or send → document; to present → deck; data the person edits over time → offer an app and make it only after the person says yes; plus the rules "at most one offer per reply" and "never make a page about a page".
Unproven: skill text; unit test `vam_pages_has_the_rubric` (new) checks each row and rule is present.
Status: met

**HP-R4.** THE SYSTEM SHALL give `SKILLS.md` these rules: never answer with React, JSX, HTML or other code for the person to run; a document, report or "artifact" is published as a page with `kind: "document"`, never left only as a `.md` or text file; build an app yourself with `page_publish kind app`, never hand it to another agent; never invent numbers, fetch them or ask; write the files, then publish in the next step; on `page_refused` or `manifest_invalid` apply every `Fix:` and publish again, at most three tries.
Unproven: skill text; unit test `vam_pages_has_the_rules` (new).
Status: met

**HP-R5.** THE SYSTEM SHALL give `SKILLS.md` short how-to sections for a card (folder, `snapshot.json`, `page.blocks`, `page_publish` with `kind: "card"`, `size`, `refresh` note, reply in one line naming Pin), a document or deck (one HTML file with `<style>`, no script, local images and fonts, `kind: "document"` or `"deck"`), a pinned card refresh run (fetch again, rewrite `snapshot.json`, publish the same path), and an app (one paragraph that says to read `vam-pages/apps.md` with `read_file` before building one).
Unproven: skill text; unit test `vam_pages_has_the_how_to_sections` (new).
Status: met

**HP-R5a.** THE SYSTEM SHALL carry into `vam-pages` the app-building guidance squrell-pa 1.5.0's `squrell-pages` skill holds (vam-marketplace PR 37: app folder, handler contract, testing with `run`, the to-do example), adapted to the split between `SKILLS.md` and `apps.md`, so HP4 can drop the listing copy without losing guidance.
Unproven: skill text; covered by `vam_pages_app_example_passes_the_checks` (new) and a review against the listing file.
Status: met

**HP-R6.** THE SYSTEM SHALL give `apps.md` the app folder (`page.json`, `page.blocks`, handler, `data/` with the snapshot inside it), the handler's stdin and stdout JSON contract, testing the handler with `run` before publishing, publishing with `path` set to `page.json` and `kind: "app"`, and one worked to-do app example whose `page.json` passes `vam_orchestrator::app_manifest::validate` (snapshot inside `dataFolder`) and whose `page.blocks` passes `vam_spec::blocks::check` against the example's starting `data/snapshot.json`.
Unproven: skill text; unit test `vam_pages_app_example_passes_the_checks` (new, in vam-orchestrator, reading the example from the built-in files).
Status: met

**HP-R7.** (Spec choice, see Spec changes.) THE SYSTEM SHALL keep `SKILLS.md` at or under 16 KiB and `apps.md` at or under 8 KiB. (changed by FA-R204)
Unproven: size; unit test `vam_pages_stays_within_its_size` (new).
Status: met

### Seeding

**HP-R8.** WHEN vamd seeds host skills into a session's skills folder (every call of `hsp_store::seed_hsp_skills` today: `manager.rs` about 1219 and 1401, `outside_action_confirm.rs` about 639), THE SYSTEM SHALL also write the `vam-pages` folder there, deleting any folder of that name first (including one from an installed package) and writing a sealed folder through `vam_storage::with_skills_writable` as the hosted seed does, so the host copy is the one the guest reads.
Scenario: `an-agent-that-may-publish-is-offered-the-pages-skill` (new); unit test `seed_replaces_a_package_folder_named_vam_pages` (new)
Status: met

**HP-R9.** WHEN writing the `vam-pages` folder fails, THE SYSTEM SHALL log it and go on with the session without the skill.
Unproven: failure path; unit test `vam_pages_seed_failure_does_not_stop_the_session` (new).
Status: met

### Offering

**HP-R10.** WHEN the guest builds the skills catalog for a run and the run's advertised tools include both `page_publish` and `load_skill`, THE SYSTEM SHALL list `vam-pages` in the catalog with its front matter description. The guest builds the catalog after it reads the advertised list (today `agent.rs` builds it at about line 130, before `list_advertised_tools` at about 135), and decides with one pure function `pages_skill_offered(advertised: &[String]) -> bool`.
Scenario: `an-agent-that-may-publish-is-offered-the-pages-skill` (new); unit test `pages_skill_offered_needs_both_tools` (new)
Status: met

**HP-R11.** WHEN the run's advertised tools lack `page_publish` or `load_skill`, or the guest could not read the advertised list (fail closed), THE SYSTEM SHALL leave `vam-pages` out of the catalog, and a `load_skill` call for `vam-pages` SHALL answer exactly `unknown skill 'vam-pages'` (the text `skill_dir_at` gives a missing skill), checked before the already-loaded branch of `load_at`; the load handler receives the advertised list (or the result of `pages_skill_offered`).
Scenario: `an-agent-that-may-not-publish-is-not-offered-the-pages-skill` (new); unit tests `vam_pages_hidden_without_load_skill` and `vam_pages_hidden_when_advertise_fails` (new)
Status: met

**HP-R12.** WHEN the agent calls `load_skill` with `vam-pages` and it is offered, THE SYSTEM SHALL return the whole `SKILLS.md` body in the tool result (as for any skill since HB2), register no tools, and leave every other offered tool unchanged.
Scenario: `an-agent-that-may-publish-is-offered-the-pages-skill` (new; the tool result contains the Blocks reference heading and the next request offers the same tools plus none new)
Status: met

**HP-R13.** THE SYSTEM SHALL leave every Cedar decision unchanged: `vam-pages` grants no tool, and an agent with `page_publish` denied is still denied.
Scenario: `an-agent-that-may-not-publish-is-not-offered-the-pages-skill` (new); `a-bad-audience-is-refused` (existing) still passes
Status: met

### Tool description

**HP-R14.** THE SYSTEM SHALL change the `page_publish` tool description to say, in its first sentence, to load the `vam-pages` skill before writing a card, document, deck or app, keeping the argument rules it states today (with the missing comma before `card` fixed) and the same input schema string, and SHALL correct the stale module comment in `page_publish.rs` that says `app` is not supported.
Unproven: description text; unit test `page_publish_description_names_vam_pages` (new; also asserts the schema string is unchanged).
Status: met

## Scenarios (new)

| Id | Proves |
|---|---|
| `an-agent-that-may-publish-is-offered-the-pages-skill` | Agent allowed `page_publish`, `load_skill`, `write_file`: the system prompt lists `vam-pages`; the model loads it; the tool result holds the rubric and the Blocks reference; no new tool is offered. |
| `an-agent-that-may-not-publish-is-not-offered-the-pages-skill` | Agent allowed `load_skill` but not `page_publish`: no `vam-pages` in the system prompt; `load_skill vam-pages` answers the unknown-skill error; a `page_publish` call is still denied. |

Both scenarios need new world pieces: an agent allowed `read_file`, `write_file`, `load_skill` and `page_publish`, and one allowed `load_skill` but not `page_publish` (the existing `agent-that-publishes-pages` has no `load_skill` rule). The first scenario's mock checks the request after `load_skill` offers the same tools as before it (`offersTool` on `page_publish`, and no tool from the skill).

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-29 | FA-R104, FA-R105 (full-apps), HP-R7, HP-R8 (harness-pages) | B | coordinator 2026-12-29 12:30Z | #634 | With rules, `apps.md` and `old-apps.md` begin with them, and the 8 KiB count without them (FA-R204, FA-R205) |
| 2026-12-24 | HP-R6 | A | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | The guide teaches the marks, `by` and one list (UA-R14, UA-R15). |
| 2026-12-10 | HP-R10, HP-R11 | A | coordinator, 2026-12-10 | none | Design said "listed when `page_publish` is offered"; the spec also requires `load_skill`, since a listed skill that cannot be loaded is a false promise. Same rule (follow the advertised list), no permission change. |
| 2026-12-10 | HP-R7 | A | coordinator, 2026-12-10 | none | Size caps are a spec choice: the reference is about 7 KB, the rest of `SKILLS.md` about 6 KB, the PA's 1.5.0 skill 15.5 KB; caps keep load cost known. |
| 2026-12-10 | HP-R5a | A | coordinator, 2026-12-10 | none | Coordinator note on the design: fold squrell-pa 1.5.0's app guidance (marketplace PR 37) into the built-in skill. |
| 2026-12-24 | HP-R6 | A | Roshan 2026-12-24 09:45Z | | The example gains a `schema`, and the guide gains `effects` (AR-R13 to AR-R15 of app repairs (`app-repairs/1-app-repairs.md`)). |
| 2026-12-24 | HP-R6 | A | coordinator 2026-12-24 19:53Z | #531 | The app guide tests with `try_app` on a copy, and `run` is only the fallback; no step deletes data (UA-R56 (`agent-apps/3-try-app.md`)). |
| 2026-12-26 | HP-R5 | B | coordinator for Roshan, 2026-12-26 19:43Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | The guide gains a "Sizes" section before "Making a card" (AH-R313). |
| 2026-12-27 | HP-R5 | A | Roshan 2026-12-27 12:51Z (layout research) | app look | The Blocks reference gains "Layout of an app", and its app example a side column. Text only. |
| 2026-12-27 | HP-R1, HP-R5, HP-R7 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | The skill also has `pieces.md` and `recipes.md`, at most 8 KB each, and `SKILLS.md` points to them (AL-R260, AL-R263). It says what to do about a layout warning (AL-R262). |
| 2026-12-28 | HP-R1, HP-R5, HP-R7 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | `pieces.md` has pop-ups and filters, and `recipes.md` a fourth recipe, "work list" (AL-R360, R361). Both stay within 8 KB. |
| 2026-12-29 | HP-R1, HP-R5, HP-R6, HP-R7 (harness-pages) | B | coordinator 2026-12-29 12:03Z | | `apps.md` teaches small apps, and `old-apps.md` joins the skill, at most 8 KiB (FA-R104, FA-R105) |
| 2026-12-29 | HP-R10, HP-R13 | A | coordinator 2026-12-29 12:18Z | | The rules stay; every agent now has `page_publish` and `load_skill` unless a rule names them (FA-R130) |
