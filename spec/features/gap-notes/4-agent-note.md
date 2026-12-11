---
feature: gap-notes
code: GN
lane: feat/gap-notes (VAM; one small Squrell-App PR on its own feat/gap-notes)
phase: GN4
title: The agent's own note (note_gap)
status: shipped
shipped: 2026-12-11
approved_by: coordinator for Roshan (Roshan 2026-12-10 03:53Z allows the coordinator to approve), 2026-12-11 00:49Z; questions 1-3 yes
approved_at: 2026-12-11
design: design/gap-notes.md (section 3 GN4 columns, 4 "Built-in tool note_gap (GN4, second cut)", 5, 6 row "Person erase", 8 row GN4, 9 question 6)
tracker: .cursor/workstreams/gap-notes.md
new_routes: []
changed_routes: []  # GET /v1/node/gap-notes keeps its row shape; only the `kind` enum gains `agent_note` (question 1)
locked_decisions_relied_on:
  - Harness decision 3: a lever ships off; `tools.noteGap` changes no profile.
  - Harness decision 6, never loosens security: the note grants nothing and asks nothing; Cedar still decides the call.
  - Harness decision 9 and N5: notes are vamd records, never memory; lessons reach memory only as owner-approved `recipe` proposals (M14).
  - GN1 route GET /v1/node/gap-notes (approved by Roshan 2026-12-10), row shape unchanged.
  - App runs get levers only from their profile (`app_runs::plan_surface`), so no shared App gets note_gap until a profile turns it on.
---

# GN4: The agent's own note

Notes: line numbers are VAM `feat/gap-notes` at `53a56b96`.

## Intent

With the lever `tools.noteGap` on, the agent may call `note_gap` up to 3 times in a run to say
what it wanted, why it was missing, and what it did instead. vamd checks the text, writes one
`gap_notes` row of kind `agent_note` (source `agent`) at once, and answers `{"noted": true}`.
Admins see these rows apart from the host's facts, labelled "The agent said", as plain text.
With the lever off (the default) nothing changes for the model.

## How it is wired (copy of existing patterns)

| Piece | Pattern copied | Where |
|---|---|---|
| Lever, left out of the record at its default | `context.recallFromLog` (skipped while at its default) | `vam-spec/src/harness.rs` `Tools`, `rule_for`, `resolve` |
| Guest offers it only with the lever on | `propose_change` (`outbox::allowed_for` with `human.proposeChange`) | `vam-runtime/src/agent.rs` about line 139 |
| Tool spec, host exec, read-only | `notifications_list_tool_spec` | `vam-runtime/src/skills.rs` `boot_candidate_tools` |
| Catalog entry, `command: host`, read-only | `notifications_tool::catalog_entry` | `manager.rs` builtins, about line 1415 |
| Host dispatch, run and agent from the leased run | the `notifications_list` branch | `host_tools.rs` about line 866 |
| Lever checked again on the host | `change_proposal::run_has_propose_change` | new `gap_notes::run_has_note_gap` |
| Plain text, no links | `change_proposal::plain`, `looks_like_link` (lines 849, 866) | reused |
| Default kept unless a rule names it | `session_targets::keep_outbox_tool` (line 385) | question 2 |
| App `tools` list never forbids it | `app_surface::OWN_TOOLS` | line 377 |

## Out of scope

- A new route, a new field in `GapNoteRow`, or any event, receipt or proto message. The
  `workaround` text is stored but not served (question 1).
- Turning the lever on in any profile (a benchmark row decides, design question 6).
- Anything that feeds note text to memory, the capability map, a prompt or a notification.
- The M12 person-erase hook itself (not built; GN4 rows join it when it is).

## Allowed routes

None new. `GET /v1/node/gap-notes` (GN1) returns agent notes as ordinary rows of kind `agent_note`.

## Requirements

**GN-R42.** THE SYSTEM SHALL accept the lever `tools.noteGap` (bool, default `false`, a free switch) in the `harness` struct, and SHALL leave it out of the harness record and digest while it is `false`, so profile digests do not move and a guest built before GN4 (which denies unknown fields) still reads the default harness.
Proves: unit test `note_gap_is_a_free_switch_left_out_while_off` in `harness.rs`.
Status: met

**GN-R43.** WHEN the run's harness has `tools.noteGap` on and the host advertises `note_gap`, THE SYSTEM SHALL offer the model `note_gap {wanted: string ≤ 120 chars, why: enum[missing_tool, missing_access, missing_info, missing_skill, other], workaround: string ≤ 200 chars}` (`wanted` and `why` required), a host-exec tool of side-effect class read-only; WHEN the lever is off, THE SYSTEM SHALL not offer it.
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled (new, `offersTool: note_gap`); with-the-lever-off-note-gap-is-not-offered (new).
Status: met

**GN-R44.** THE SYSTEM SHALL list `note_gap` in each session's built-in catalog as `command: host`, side-effect class read-only, permission target `builtin:note_gap`, kept by default like the outbox tools unless a rule names it (an explicit deny leaves it out), and SHALL add it to `app_surface::OWN_TOOLS`.
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled (agent with `default: deny`); unit test in `session_targets.rs` (an explicit deny removes it).
Status: met

**GN-R45.** WHEN `note_gap` is called in a run whose harness has `tools.noteGap` off, THE SYSTEM SHALL answer a tool error "note_gap is not enabled for this run (the harness switch tools.noteGap is off)." and write nothing.
Unproven: the guest never offers it with the lever off; unit test `note_gap_is_refused_with_the_lever_off` in `gap_notes/tests.rs`.
Status: met

**GN-R46.** WHEN `note_gap` is called, THE SYSTEM SHALL check on the host that `why` is one of the five values, `wanted` is 1 to 120 characters, `workaround` at most 200, both plain text (`change_proposal::plain`) with no links (`looks_like_link`), and no other field is present; a failed check SHALL be a tool error naming the field, and nothing is written.
Proves: unit test `note_gap_checks_its_arguments` (a link, an HTML tag, 121 chars, an unknown `why`, an extra field).
Status: met

**GN-R47.** WHEN the checks pass, THE SYSTEM SHALL write one `gap_notes` row at once (not at run end) with `kind` `agent_note`, `source` `agent`, `reason` the `why` value, `subject` the trimmed `wanted` (cut to 253 bytes on a character boundary), `text` the trimmed `workaround`, `fix_change` empty, `hits` 1, and `run_id`, `space_id`, `agent_urn`, `agent_version` taken from the leased run, never from the arguments; and SHALL answer exactly `{"noted": true}`.
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled.
Status: met

**GN-R48.** WHEN the same `why` and `wanted` are noted again in the run, THE SYSTEM SHALL add 1 to that row's `hits` and keep its first `text`; WHEN the run's `agent_note` rows already hold 3 hits in all, THE SYSTEM SHALL answer a tool error starting `note_gap: limit` ("note_gap: limit reached. A run may note 3 gaps; carry on with the task.") and write nothing.
Proves: a-fourth-gap-note-in-one-run-is-refused (new).
Status: met

**GN-R49.** WHEN vamd starts on a store whose `gap_notes` table lacks them, THE SYSTEM SHALL add `text TEXT NOT NULL DEFAULT ''` and `source TEXT NOT NULL DEFAULT 'host'`; the run-end writer SHALL keep writing `source` `host` and never kind `agent_note`, and its 64-note cap SHALL count host notes only.
Proves: unit test `schema_adds_text_and_source_to_an_old_table`.
Status: met

**GN-R50.** WHEN an admin reads `GET /v1/node/gap-notes`, THE SYSTEM SHALL return agent notes as rows of kind `agent_note` grouped like the others (`reason` the `why`, `subject` the `wanted`), with no new field and never the `text`; `docs/api/openapi.yaml` (`GapNoteRow.kind` enum) and the proto comment SHALL list `agent_note`.
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled (body has the row and lacks the workaround text).
Status: met

**GN-R51.** WHEN an admin runs `vam node gap-notes`, THE SYSTEM SHALL print the host rows first, then a line "The agent said:" and one line per `agent_note` row (`"<subject>" (<why in words>) runs=N agents=N last-seen=...`), as plain text.
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled (CLI step).
Status: met

**GN-R52.** THE SYSTEM SHALL keep agent note text out of every prompt, memory write or proposal, capability map, event payload, receipt and notification: the tool's result holds no note text, and the guest-tool outcome event carries only the tool name and exit code.
Proves: the-agent-notes-a-gap-and-admins-see-it-labelled (the tool result is exactly `{"noted": true}`); unit test that `gap_notes` text is read only by the report query.
Status: met

**GN-R53.** WHEN a Space is erased or a note passes 90 days, THE SYSTEM SHALL delete agent notes as it does host notes (GN-R10); WHEN memory's M12 person-erase hook is built, the `agent_note` rows of that person's runs SHALL join it.
Proves: unit tests `space_erase_drops_agent_notes` and `sweep_drops_notes_older_than_90_days` (extended with an agent row). The M12 part is tracked, not built here.
Status: met

**GN-R54.** (Squrell-App) WHEN the "What would have helped" section has rows of kind `agent_note`, THE SYSTEM SHALL leave them out of the main table and the fallback sentence, and show them below it under "Notes from agents", each as "The agent said:" followed by the subject as plain text (never a link or HTML, cut at 120 characters), the `why` in words, runs, agents and last seen.
Unproven: app UI; unit tests in `src/services/gapNotes.test.ts` and `src/components/org/OrgSettingsGapNotesWorkspace.test.tsx` (a subject with `<a href=...>` and `https://...`).
Status: met (Squrell-App PR 106, merge 6ed3b1e)

## Scenarios (new, `e2e/scenarios/`, all `needs: process`, `status: pending`)

The lever is turned on with `chat: { harness: { tools: { noteGap: true } } }`. Route reads use
`?agent={{urn:...}}`, as GN1's scenarios do. Each scenario uses its own `wanted` text.

| Scenario | Shape |
|---|---|
| `the-agent-notes-a-gap-and-admins-see-it-labelled` | `agent-with-builtins` (default deny), lever on: mock rule `offersTool: note_gap` calls `note_gap {wanted: "a CRM export tool", why: missing_tool, workaround: "asked the user to paste the list"}`, then replies "Noted." after the tool. Thread tool result contains `{"noted":true}`; route has `"kind":"agent_note","reason":"missing_tool","subject":"a CRM export tool"` and lacks "paste the list"; CLI prints "The agent said:" and the subject. |
| `with-the-lever-off-note-gap-is-not-offered` | Same agent, no lever: mock rule `offersTool: note_gap` replies "offered", else "not offered"; thread contains "not offered"; route lacks `agent_note`. |
| `a-fourth-gap-note-in-one-run-is-refused` | Lever on: mock calls the same `note_gap` until a tool result contains `note_gap: limit` (rule `anyContains`), then replies "Stopped."; route row has `hits` "3" and `runs` "1". |

## Questions

1. Keep agent notes inside the existing row shape (kind `agent_note`, `reason` = why, `subject` = wanted), store `workaround` in `text` without serving it, and only add `agent_note` to the `kind` enum? Recommended: **yes**. No new field means no route change for Roshan; the enum value is named in design section 3. Serving `workaround` would need a new `GapNoteRow` field: a Roshan question for a later phase, if ever.
2. Keep `note_gap` by default for agents whose policy says `default: deny`, as the outbox tools are (an explicit deny still removes it)? Recommended: **yes**. Most agents use `default: deny`; without this the lever does nothing for them. The tool writes one admin-only row and reaches nothing outside vamd.
3. Ship the Squrell-App change (GN-R54) with GN4? Recommended: **yes**. Without it, GN2's fallback would show the agent's words as "Agents were held back: ...", unlabelled, as if vamd had found them.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | GN-R47, R50 | A | coordinator 2026-12-11 00:49Z | spec | Design says note text is "stored fenced". The spec keeps it apart by `kind` `agent_note` and `source` `agent`, checks it plain with no links on entry, and labels it on every reader; it is not wrapped in the vendor-text fence block, whose markers would leak into the route and the app. |
| 2026-12-10 | GN-R47 | A | coordinator 2026-12-11 00:49Z | spec | Design names one `text` column (200 chars) for an agent note with two texts. `wanted` (120) goes in `subject` so rows group by it and the route serves it unchanged; `workaround` (200) goes in `text`. |
