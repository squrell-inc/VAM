---
title: Jig
description: The closed UI catalog, the IR every chat card is drawn from, and the five built-in jigs.
status: shipped
proves:
  - progress-shows-while-the-task-runs
  - question-waits-for-an-answer-and-resumes
---

The catalog, the IR and the host checker are built. There is no renderer yet (see the planned section at the
end). `post_message`, `show` and `ask_user` (below) are the tools that use the checker.

Proved: a `show` whose data breaks the schema is refused with a typed error
(`progress-shows-while-the-task-runs`), and a `vam.question` answer that breaks the result schema is refused
and the question stays open (`question-waits-for-an-answer-and-resumes`). The IR checker `check_ir` and the
form generator have no test or scenario outside `crates/vam-spec/src/jig/tests.rs`, so they are not proved.
`long-task-posts-progress` posts only plain messages and no card, so it does not exercise the jig and is not cited.

A **jig** is a small, declarative piece of UI made only from a closed catalog of
primitives. The model picks a built-in jig and fills data; it never writes UI.
`vamd` checks the data before anything is drawn and checks every answer before
the task resumes. The files are in `spec/jig/`
and are embedded in `vam-spec` (`vam_spec::jig`).

## The IR

The checked form of a jig is its **IR**, plain JSON. The app paints only the IR.

```json
{
  "version": 1,
  "catalog": "vam/1",
  "jig": "vam.question",
  "root": "root",
  "state": { "answer": "" },
  "nodes": {
    "root": { "type": "Stack", "children": ["q", "free", "send"] },
    "q": { "type": "Text", "props": { "text": { "$data": "/question" } } },
    "free": { "type": "TextArea", "props": { "label": "Answer", "value": { "$state": "answer" } } },
    "send": { "type": "Button", "props": { "label": "Send", "action": { "event": "submit", "with": ["answer"] } } }
  }
}
```

- `catalog` names the catalog and its version. A host that does not know it
  refuses the IR.
- A prop is a literal or a binding: `{"$data": "/path"}` reads the jig's input
  data, `{"$state": "name"}` reads a state variable. Input elements bind only to
  state.
- A user action is a named event on a `Button`: `submit` ends an ask (the result
  holds every name in `set`, with its literal, and every name in `with`, with
  its current state value; a name in both takes the `set` literal) and `set`
  assigns a state variable. `Query` and `Mutation` are reserved and refused.
- A node may carry `visible` or `hidden`, a binding that shows or hides it by
  whether the bound value is empty.
- The schema is `spec/jig/ir.schema.json` (draft-07); the TypeScript types are
  `spec/jig/ir.d.ts`.

## The catalog (`vam/1`)

Stack, Text, List, Badge, KeyValue, ProgressBar, Input, TextArea, NumberInput, Toggle,
Select, MultiSelect, DateInput, FileInput and Button. `spec/jig/catalog.json`
lists each one's props in order, their types, the closed style tokens (`gap`,
`tone`) and the allowed actions. There is no free CSS and no HTML.

`List` repeats one child subtree over an array bound with `{"$data": "/path"}`. Inside that subtree
`{"$item": "/ptr"}` reads a field of the current element. A `List` paints at most 100 items and then "and N more",
and it is display only: it has no selection. A `List` inside a `List` is an error.

## The checker

| Function | Checks |
|---|---|
| `check_ir(ir)` | An IR against the catalog: unknown primitive or prop, wrong type, missing prop, bad token, a binding to a missing path or state, an unknown action, `Query` / `Mutation`, children that do not exist, cycles. Every error names a path. |
| `check_data(jig, data)` | The data of `show` / `ask_user` against the built-in's input schema: wrong type, extra field, oversize string, missing field. |
| `check_result(jig, data, result)` | A submitted answer against the result schema and the offered-items rule: a selection or choice can hold only what was offered. |

## Built-in jigs

| Jig | Input | Result |
|---|---|---|
| `vam.approve` | `tool`, `args_summary`, optional `reason` | `decision` (`approve`, `deny`, `always`, `always_deny`), optional `reason` |
| `vam.question` | `question`, optional `choices` (strings) or `options`, `context`, `points`, `recommended`, `recommendedReason` | `answer` (a string; one of `choices` when given, any text with `options`) |
| `vam.progress` | `label`, `done`, `total` (integers), optional `message`, optional `card_id` | none |
| `vam.playbook_start` | `playbook`, optional `description`, `inputs_schema` | the playbook's inputs, checked against `inputs_schema` |
| `vam.gate_default` | `question`, `response_schema` | the gate's response, checked against `response_schema` |

A `vam.question` with `options` can explain the choice:

| Field | Limits |
|---|---|
| `question` | 1 to 2,000 characters |
| `context` | background, 1 to 800 |
| `points` | 1 to 5 strings of 1 to 200 |
| `options` | 2 to 4 of `label` (1 to 75), `detail` (1 to 200), optional `good` and `bad` (1 to 120) |
| `recommended` | exactly one option's label; comes with `recommendedReason` |
| `recommendedReason` | 1 to 200 |

A card cannot have both `choices` and `options`, two options with the same label (ignoring case and
outer spaces), or a new text field that is only white space. With `options` the person may press one
or write their own words: any text of 1 to 4,000 characters that is not only white space.

`card_id` lets a later `show` with the same id update the card in place. The
IR of `vam.gate_default` and `vam.playbook_start` depends on the schema, so the
file holds a frame and a generator rule: one form element per property
(required ones first, then by name), chosen from the property's type, `enum` and
`format`.

## Posting from a task: `post_message` and `show`

A task can tell the user how it is going while it works.

- `post_message {text}` posts a short plain-text progress message (at most 4 KiB).
  It is always offered. The system prompt asks the model to post one when
  something surprising turns up, and says that vamd shows the agent's to-do step
  changes itself (see [Tools](/runtime/tools/#todo_write-and-the-task-board)).
- `show {jig, data}` shows a built-in card. The only one built is
  `vam.progress` (`{label, done, total, message?, card_id?}`, at most 16 KiB of
  data). It is offered only when the run turns the harness switch `human.jig` on
  (`harness: {human: {jig: true}}`). A later `show` with the same `card_id`
  updates that card.

Each call passes the argument check and the policy check like any builtin, then
goes to the host through the port-52 method `PostOutbox`. The host does not trust
the guest: it checks that the lease belongs to the run; that the capability token
is the one the policy check returned for exactly these arguments (single use); for
a card that `human.jig` is on, the size caps, that the jig is a built-in Show jig,
and the data with `check_data`; and the rate (60 accepted posts per run per
minute). A failure is a typed tool result and records nothing, for example
`invalid data for vam.progress: /done: ...` or `rate limited: ...`. A post that
passes emits `outbox.message {text}` or `outbox.card {jig, data, card_id?}` on the
run's events. Strings are data and are shown as text only.

**Permission.** A host overlay permits `post_message` and `show`, as it permits
`start_playbook`, so an agent whose tools default to deny keeps both. Two things
remove them: a rule that names the tool exactly (`builtin:post_message` or
`builtin:show` set to deny), and an org or source deny. A wildcard `tools:*` deny
does **not** remove them. Every call still gets its `policy.decided` event, and an
explicit `ask` rule still asks. (An agent's own Cedar `forbid` also wins on the
legacy policy path.)

## Asking the user: `ask_user`

`ask_user {jig, data}` asks the run's owner a question and waits. `vam.question`
(the fields above, result `{answer}`) is always offered; the other built-in
Ask jig, `vam.approve`, only when the run has `human.jig` on. It passes the
argument check and the policy check like the other builtins (the same overlay
permits it, so an agent whose tools default to deny keeps it).

The host checks `data` with `check_data` first; bad data is a typed tool result
(`invalid data for vam.question: ...`) and no approval exists. Otherwise it creates an
approval of kind `question` (claims: tool `ask_user`, `requested_args {jig, data}`,
`approval_message` = the question, the jig's result schema as the response schema),
the task suspends exactly as for a tool approval, and the run is `PAUSED` with
`waiting_for: INPUT` (`APPROVAL` for a tool approval, `GATE` for a gate).

The owner answers with `POST /v1/approvals/{id}/decide`, decision `SUBMITTED` and a
`response`. The host refuses an answer over 16 KiB of JSON, then checks it with
`check_result` (with `choices`, the answer must be one of them; with `options`, any text
that is not blank); a refused answer is
a 4xx and the question stays pending. A valid answer resumes the task (warm or
cold) and is `ask_user`'s tool result. A question takes no grant: `APPROVED`, `AMENDED` and the
Always allow / Always deny choices are refused, and a second `ask_user` asks again. A steer sent
while a question is pending is held and delivered after the answer. A stop cancels
the question ("stopped by user"). The run receipt lists the answer under `questions`
as a human decision of kind `question`.

### Skip

`REJECTED` on a question means the person skipped it. The task resumes with its tools on, and
`ask_user`'s result is `{"skipped": true, "note": "..."}`: the note tells the agent to carry on with
the parts that do not need the answer, to leave alone a step that cannot be undone or needed the
person's OK, and to say what it left out or assumed. The approval and the receipt record `REJECTED`,
with who and where, as before. A question that expires, or a run the person stops, is not a skip.

- A skipped question is not asked again in that run (same `question` text, ignoring case and outer
  spaces), and after three skips in a row the run asks no more questions. An answer sets the count
  back to zero. No card opens; the agent is told to carry on without it.
- A playbook run that cannot finish after a skip is sent back once, naming the missing steps, and
  again only if fewer are missing than the last time. Then the run fails and names them.

Turning down a proposed change (`propose_change`) is still a refusal.

A `submit` result is the union of the button action's `set` names (literals) and its
`with` names (state values), so `vam.approve` carries `decision` from `set`. Its
`decision` is `approve`, `deny`, `always` or `always_deny`.

## Cards a skill ships for its tools

A skill tool can name cards in `ToolSpec.ui` (`proto/vam/v1/skills.proto`): `show` for a successful result (needs
`output_schema_json`) and `ask` for the approval of a call. Each name is a JSON IR file `jigs/<name>.json` in the
skill package. The host checks the cards at publish (a bad card is a 400 naming the tool, file and JSON pointer)
and again when a session starts, and a run reads only the checked IRs
(`crates/vam-orchestrator/src/skill_cards.rs`).

## Planned

These are not built: queries and mutations (the names are reserved and refused), tables, composed components,
packages, agent-written `.jig` files, and any A2UI adapter. `spec/jig/a2ui.md` maps the catalog and IR to A2UI
v0.9.1 on paper so an adapter can be written later without changing the IR.
