# App switches: let a developer say what the agent may do

Lane 5 of the Better VAM harness programme. Branch `feat/app-switches`. Spec code `AS`.
Scope: approved by Roshan 2026-12-09 (scope page "Better VAM harness: scope", lane 5;
choices A1 to A6 and N1). Read against VAM main `0ae71a9` (rc.6).
**Design approved 2026-12-10** by the coordinator under Roshan's harness delegation, with all
seven questions answered as recommended (question 1: a clear release note).

## 1. What it solves

A developer who puts a VAM agent behind a plain chat box on their own site cannot say "never
ask a person", "no delegating", "no pages" or "approvals are refused here". The harness plans
steps the box cannot show, and the customer gets stuck. This lane adds one record per shared
App, the **switches**, that can only take power away, plus SDK 0.2.0 to use it.

Rules from the approved scope: switches are the real control; presets only fill in switches;
vamd turns switches into a forbid-only Cedar overlay; an App key can only narrow; the owner
sets the ceiling (an org admin for a `prod` App).

## 2. How it works

```mermaid
flowchart TD
  O["Owner: PUT /v1/apps/{id}/surface<br/>preset and/or switches"] --> S[("app_surfaces<br/>one row per change")]
  K["Developer backend, SDK 0.2.0<br/>POST /v1/runs with inputs.surface"] --> R["vamd start_run"]
  S --> R
  R -->|"wider than the App's?"| X["400: can only narrow"]
  R -->|"raw inputs.harness from an App key?"| X2["400: harness is for the bench"]
  R --> E["Effective switches =<br/>App switches AND run switches AND what the client can show"]
  E --> ST[("Stamped on the run<br/>inputs.surface host record")]
  ST --> G["Session start: generated forbid overlay<br/>joins the App limit gate"]
  ST --> M["Memory offer: space kind only if memory = read"]
  ST --> N["One short per-run note for the model<br/>(plain text, ask in text, state assumptions)"]
  G --> L["Agent loop: forbidden tools are not offered,<br/>and are denied if called"]
  M --> L
  N --> L
  L --> RC["Receipt: surface preset, digest, switches"]
```

```mermaid
sequenceDiagram
  participant D as Developer backend (SDK)
  participant V as vamd
  participant P as Policy point (Cedar + App gate)
  participant A as Agent (guest)
  D->>V: POST /v1/runs {spaceId, inputs: {prompt, surface: {make: false}}}
  V->>V: resolve App, read App switches (or the default), narrow, stamp
  V->>A: start run (inputs.surface record, memory_kinds)
  A->>P: which tools may I offer?
  P-->>A: list without the forbidden tools
  A->>P: call a tool that waits for approval
  P-->>A: denied: this App takes no approvals
  A->>D: answer in text (via events)
  V->>V: receipt carries the effective switches
```

### Order of layers

```mermaid
flowchart LR
  AV["Agent version Cedar"] --> AL["App limit (owner's own forbids)"] --> AS["App switches (ceiling)"] --> RS["Run inputs.surface"] --> SH["What the client can show"] --> EF["Effective set"]
```

Each layer can only remove. Nothing here loosens Cedar (harness decision 6).

## 3. The switches, first cut

| Switch | Values | Turned into |
|---|---|---|
| `ask_user` | on / off | forbid `Tool::"ask_user"` |
| `ask_person` | on / off | forbid `Tool::"ask_person"` |
| `approvals` | `owner` / `deny` | `deny`: forbid every call when `context.hitl_approved == true`, so a tool that would wait for approval is neither offered nor run |
| `delegate` | on / off | forbid `Tool::"delegate_run"` |
| `make` | on / off | forbid `Tool::"page_publish"` |
| `memory` | `off` / `read` / `read_write` | `off`: the `space` kind is not offered; `off` and `read`: forbid `Tool::"remember"`; `read_write`: no switch forbid, saves still go through the memory broker |
| `tools` | `all` / `read_only` / list of names | one forbid per connector tool in the session catalog that is not allowed (by name, or by side effect for `read_only`) |
| `show` | subset of `markdown`, `cards`, `asks`, `pages` | no `asks` → `ask_user` off; no `cards` → forbid `Tool::"show"`; no `pages` → `make` off; no `markdown` → note "reply in plain text" |

- Built-in tools the loop needs (`task_complete`, `post_message`, `todo_write`, `memory` run
  kind and so on) are never touched by `tools`.
- A switch from the later list (`web`, `schedules`, `fix_cards`, `background`, show `streaming`,
  `files`, `progress`) is refused as "not built on this version", the way harness switches are.
- `memory: read_write` (Roshan, 2026-12-10) lifts the `remember` forbid and leaves each save to
  the memory broker's own rules, as before switches. Personal Apps keep today's memory.
- `show: pages` is refused on a shared App: App keys cannot read pages yet (later list).

### Presets (labels that fill switches)

| Preset | ask_user | ask_person | approvals | delegate | make | memory | tools | show |
|---|---|---|---|---|---|---|---|---|
| **answer** (default) | off | off | deny | off | off | off | read_only | markdown |
| **assistant** | on | off | owner | off | on | read | all | markdown, cards, asks |
| **agent** | on | on | owner | on | on | read | all | markdown, cards, asks |

A PUT may name a preset and then change single switches, e.g. `{preset: "answer", tools:
["kb.search"]}`. vamd stores the full resolved switches; the preset name is kept as a label.

A **shared App with nothing set** runs as **answer** (A3). A **personal App** (and so the
Squrell App) has no switches: the routes answer 400 for it, and its runs are unchanged.

## 4. Data

| Where | Field | Type | Written by |
|---|---|---|---|
| new table `app_surfaces` | `app_id`, `seq`, `surface_json`, `digest`, `set_by`, `set_at`; key (`app_id`, `seq`) | text, int, JSON text, `sha256:` text, user id, unix secs | vamd on each PUT (history kept, like `app_limits`) |
| run spec | `inputs.surface` | host record `{preset, digest, switches, narrowedBy}` | vamd at run start; replaces the caller's object; never re-resolved on resume |
| receipt | `surface` | same record minus nothing secret | vamd receipt builder |

`inputs.surface` joins the host input fields, so a playbook's strict input schema never sees it.
A caller cannot send a pre-built record: `digest` or `switches` in a caller's object are
unknown keys and refused.

## 5. Interfaces

### `GET /v1/apps/{id}/surface`

- Who: the owner, an org admin, or an App key of this App (read only).
- 200: `{surface: {preset, ask_user, ask_person, approvals, delegate, make, memory, tools, show},
  digest, seq, setBy, setAt, isDefault}`. With nothing set: the answer preset and `isDefault: true`.
- 400 personal App; 404 unknown or foreign App.

### `PUT /v1/apps/{id}/surface`

- Body: `{preset?, ...switches}`. Missing switches come from the preset, or from the current
  record when no preset is named.
- Who: the owner while the App is `staging`; only an org admin once it is `prod` (A5, same rule
  as the App limit). An App key: 403.
- 200: the stored record as GET returns it. Also `unknownTools: [..]` when `tools` names a tool
  the pinned agent does not have (accepted, not an error).
- 400: unknown switch; later-list switch; bad value; `show: pages` on a shared App; personal App.
- 403: not owner, prod without admin, App key. 404 unknown App.

### `POST /v1/runs` (existing route, new input)

- `inputs.surface`: optional object with the same switch names; App-key runs only.
- Each value must be equal or narrower than the App's: on → off, owner → deny, read → off,
  `all` → `read_only`, `all` → list, list → smaller list, `show` → subset (`read_only` → list is
  refused: a list is checked by name only; Roshan, 2026-12-10). Wider: 400
  `surface.<switch> can only narrow the App's setting`.
- On a run without an App key: 400 `inputs.surface is for shared App runs`.
- App key sending `inputs.harness`: 400 `inputs.harness is for the bench; App keys use
  inputs.surface` (A2).
- A message steered into a live task with a different `inputs.surface`: 409 `a live task keeps
  its switches`.

### CLI

`vam apps surface show <app>` and `vam apps surface set <app> --preset answer --tools kb.search,kb.read --memory read`,
built on the two routes.

### SDK `@squrell/app-sdk` 0.2.0

```ts
const vam = createClient({ apiKey, appId, surface: { make: false } }); // default narrowing
await vam.startRun({ spaceId, prompt, surface: { tools: ["kb.search"] } }); // merged, narrow only
const s = await vam.surface(); // the App's switches (GET route)
```

Typed switch names and values. `startRun` merges the client default and the per-run object
(the narrower value wins) and sends `inputs.surface`. No new built-in tool.

## 6. Permissions and safety

- Every generated statement is `forbid (principal in App::"<id>", ...)`, so it passes the same
  check as an owner-written App limit (`validate_app_limit`); a test asserts this.
- The overlay joins the session's existing App limit gate, so the tool list the model sees and
  the execute check agree, and every denial is audited like any other Cedar deny.
- An App key can read the switches and narrow one run; it can never raise them. A leaked key
  cannot widen the agent.
- Deny messages the model sees: "This App does not take approvals, so <tool> can't run here.
  Say what you would have done." and the plain Cedar denial for other switches.
- The receipt carries preset, digest and the effective switches, so every run says what it ran
  under.
- Switches only remove, so they ship without a benchmark row (A6).

## 7. Failure paths

| Case | What happens |
|---|---|
| Stored switches no longer parse (bad row, downgrade) | The run does not start: 500 naming the App, the same rule as an unusable App limit. Never a silent fallback to wider. |
| Switches change while a run is live | The run keeps its stamped record; resume reads it. New runs get the new one. |
| An approval was already waiting when `approvals` becomes `deny` | It stays; the change applies to new runs only. |
| vamd crash mid-run | Resume reads the stamped record; nothing is resolved again. |
| The App's pin moves to a version without a listed tool | That forbid is harmless; the tool is simply absent. GET shows the list as set. |
| Memory broker not approved | The `space` kind is not offered anyway; `memory: read` changes nothing. |
| App deactivated or Space deleted | No runs start (existing rules); history stays. |
| Revoked App key | 401 as today; switches untouched. |

## 8. What it changes in existing designs

| Item | Effect | Approval |
|---|---|---|
| App limit (`vam-apps-spaces.md` Phase 5) | Extends: a generated forbid overlay joins the same gate | In scope |
| D2: App-run approvals go to the App owner | Extends: `approvals: owner \| deny`; deny in the answer preset | A4, approved |
| `design/harness.md:279`, "a run may override single switches for the bench only" | Builds on: App keys now refused for raw `inputs.harness`; Apps use switches | A1, A2, approved |
| Shared-App memory: the `space` kind is offered today | Deviates: off unless `memory: read`; default off | A3, N1, approved |
| Shared Apps with nothing set get every tool today | Deviates: they run as the answer preset after upgrade | A3, approved (see question 1) |
| Decision 3: a lever needs a benchmark row | Switches that only remove are exempt | A6, approved |
| App key route list (`api/auth.rs`) | Extends: adds `GET /v1/apps/{own}/surface` | A1, approved |
| Squrell App | No change in the first cut; it runs personal Apps | n/a |

No new protocol, no new tool, no change to Spaces, nothing loosened. Nothing here goes beyond
the approved scope.

## 9. Phases

1. **AS1 Switches record and routes** — `app_surfaces`, presets, validation, default, GET/PUT,
   App key read, CLI. S–M. Depends on nothing.
2. **AS2 Switches enforced on runs** — `inputs.surface` narrowing and stamping, generated
   overlay in the App gate, memory switch, show effects, approvals deny, per-run note, receipt,
   App keys refused for raw `inputs.harness`. M. Depends on AS1.
3. **AS3 SDK 0.2.0** — `surface` on `createClient` and `startRun`, `surface()`, types, docs,
   openapi; npm release after the lane is on main (staged, Roshan approves). S. Depends on AS2.

Squrell-App gets no phase in this lane; its lane branch is cut only if a phase needs it.

## 10. Later, tracked

- Switches `web`, `schedules`, `fix_cards`, `background` (after background agents), show
  `streaming`, `files`, `progress`.
- Page read route for App keys, so shared Apps can show pages.
- Developer escalation text for hand-offs.
- A history route for switches (a new route: Roshan's choice).
- App switch screen in the Squrell App; owner-side SDK helper; agent spec hint.

## 11. Questions

1. Existing shared Apps flip to the answer preset on upgrade (approved A3, but live Apps lose
   asks, approvals and Space memory). Recommended: **apply A3 as approved**, with a release
   note and the one-liner `vam apps surface set <app> --preset agent` (add `--memory read_write` where the App saved Space memory) for anyone who wants today's
   behaviour.
2. App key sends raw `inputs.harness`: refuse with 400, or drop it quietly? Recommended:
   **refuse with 400**, so the developer knows.
3. `inputs.surface` wider than the App's: refuse, or clamp? Recommended: **refuse with 400**.
4. `inputs.surface` on a personal or non-App run? Recommended: **refuse in the first cut**.
5. A steer into a live task with different switches? Recommended: **409, the task keeps its
   switches**.
6. Serve switch history? Recommended: **store it now, serve it later** (a history route would
   be new and goes to Roshan then).
7. `tools` names a tool the agent doesn't have? Recommended: **accept, return `unknownTools`**.

None of these changes a route, protocol or approved decision, so the coordinator can answer
them.

## 12. Status

Approved 2026-12-10. Next: the AS1 spec at `spec/features/app-switches/1-switches-record.md`.
