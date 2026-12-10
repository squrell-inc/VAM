# Lane 8 design: harness pages for every agent

Lane 8, branch `feat/harness-pages` (VAM; Squrell-App and vam-marketplace for later phases). Spec code **HP**, specs at `spec/features/harness-pages/`.
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw) · plan: [Better VAM harness](https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q) (P1 to P3, N3) · detail: [Pages and cards](https://claude.ai/artifact/Pt8PKfp22dHCvJmR7UZzKe) (approach A-2).
Code read on VAM main `6f0de04`, Squrell-App main, vam-marketplace main (squrell-pa 1.4.1).

## 1. What it solves

VAM can publish cards (Blocks), documents, decks and app pages, but no agent is told when or how. Squrell PA only learned it from a listing-only skill (`squrell-pages`, marketplace PRs 35 and 36); before that it wrote React, saved bare `.md` files and handed "build an app" to another agent.
This lane makes vamd give every agent that may publish a built-in pages skill (what to make, plus how to write cards, documents, decks and apps), adds a "Refresh every morning" offer to cards, and lets the PA drop its own copy.

## 2. How it works

```mermaid
flowchart TD
  S["Session starts"] --> SEED["vamd seeds the vam-pages skill into the skills folder, beside hosted skills"]
  SEED --> CAT{"Guest builds the skill catalog: is page_publish offered this run?"}
  CAT -->|"no"| HIDE["vam-pages left out of the catalog: no cost, no false promise"]
  CAT -->|"yes"| LINE["One catalog line: 'Make a card, document, deck or app the person opens again'"]
  LINE --> ASK["Person asks"]
  ASK --> M{"Model: what fits? (rubric in the catalog line and skill)"}
  M -->|"short answer"| R["Plain reply"]
  M -->|"numbers to see again, a document, a deck, an app"| L["load_skill vam-pages: rubric, rules, Blocks reference, app outline"]
  L --> W["write_file: page.blocks + snapshot.json, or index.html, or app folder"]
  W --> P["page_publish (next step)"]
  P -->|"page_refused + Fix lines"| W
  P -->|"ok"| CARD["outbox.card event"]
  CARD --> OFF{"vamd adds offers: is schedule_create offered this run and kind is card?"}
  OFF -->|"yes"| O1["offers: refresh_daily"]
  OFF -->|"no"| O0["offers: empty"]
  O1 --> APP["Squrell-App draws the card: Pin (today) + Refresh every morning"]
  O0 --> APP
  APP -->|"tap Pin"| PIN["POST /v1/pins by the person (unchanged)"]
  APP -->|"tap Refresh every morning"| MSG["App sends a normal chat message on the same thread"]
  MSG --> SCH["Agent calls schedule_create, which asks the person first (unchanged)"]
```

```mermaid
sequenceDiagram
  participant P as Person
  participant A as Squrell-App
  participant V as vamd
  participant G as Guest agent
  P->>A: "How are sales this week?"
  A->>V: POST /v1/runs
  V->>V: seed vam-pages, advertise page_publish + schedule_create per rules
  V->>G: run (catalog lists vam-pages)
  G->>G: load_skill vam-pages, fetch data, write snapshot.json + page.blocks
  G->>V: page_publish kind card
  V->>V: clean + compile, store version
  V-->>A: outbox.card {pageId, kind, offers:["refresh_daily"]}
  A-->>P: card with Pin and Refresh every morning
  P->>A: tap Refresh every morning
  A->>V: POST /v1/runs "Refresh the card 'Sales this week' every morning at 8:00"
  G->>V: schedule_create (ask rule: approval card)
  P->>A: approve
```

- The skill is text only. It adds no tool and no permission: `page_publish` stays decided by each agent's rules (`builtin:page_publish`), as today.
- App switches (lane 5) need no extra work: when a switch removes `page_publish` or `schedule_create`, the skill or the offer disappears with it, because both follow the run's advertised list.

## 3. Data

No new table or column.

| What | Type | Written by |
|---|---|---|
| `vam-pages/SKILLS.md` in the session skills folder | text file, built into vamd (`include_str!`) | vamd at session seed (same two places as `hosted-*` skills) |
| `offers` on the `outbox.card` payload of a page card | array of strings, today only `"refresh_daily"`; empty array when none | vamd in `page_publish::append_page_card` |
| (HP3) memory kind `pages` | answered live from the `pages` and `pins` tables, nothing stored | vamd `memory_tool` |

## 4. Interfaces

**No new route.** One new field on an existing event, approved as P1:

| Event | Field | Meaning | Old clients |
|---|---|---|---|
| `outbox.card` with `source: "page"` | `offers: string[]` | Buttons the app may draw. `refresh_daily`: kind is `card` and `schedule_create` is offered to this run. | Ignore it (unknown field). |

**Built-in skill `vam-pages`** (no tools; loaded with `load_skill`, read-only):

| Part | Content |
|---|---|
| Catalog line | "Make a card, document, deck or app the person can open again; load before writing any of them." |
| What to make | The rubric: short answer = reply; numbers to see again = card; changing numbers = card with refresh note; long text to read or send = document; to present = deck; data the person edits over time = offer an app first. At most one offer per reply; never make a page about a page. |
| Rules | Never answer with React, JSX or code to run; a document is a published page, never only a `.md` file; build an app yourself, do not hand it to another agent; never invent numbers; write first, publish in the next step; fix every `Fix:` line, give up after three tries. |
| Cards | Folder, `snapshot.json`, `page.blocks`, `page_publish kind card`, size, refresh note; the full Blocks reference (`spec/page/blocks/reference.md`, about 1,800 tokens) inline. |
| Documents and decks | One HTML file, `<style>`, no script, local images and fonts; `kind document` or `deck`. |
| Apps | Folder with `page.json`, `page.blocks`, handler, data folder; `kind app` with `path` = `page.json`; ask before making one. Detail in `vam-pages/apps.md`, read with `read_file` only when building an app. |
| Refresh | When a pinned card refresh run arrives: fetch again, rewrite `snapshot.json`, publish the same path. |

**`page_publish` description**: shorter, names the skill ("load vam-pages first"); the stale "pages are not built" comment at `page_publish.rs:14` goes.

**(HP3) memory kind `pages`** on the existing `memory` tool (approved N3, P2): input `{kind: "pages"}`, output up to 50 of the person's pages in this Space (pageId, title, kind, path, version, updatedAt, pinned yes or no), newest first. Read-only. Lets the agent update a page instead of making a duplicate.

## 5. Permissions and safety

- Nothing loosens: the skill is text; publish and schedule stay behind their Cedar rules, and `schedule_create` still asks first.
- The skill appears only when `page_publish` is in the run's advertised list; the offer only when `schedule_create` is.
- vamd owns the skill folder: a package skill also named `vam-pages` is overwritten by the host copy at seed (same as `hosted-*`), so a listing can't spoof it.
- Pinning stays the person's tap. No `page_pin` tool (P3).
- The `pages` memory kind (HP3) lists only the run's own Space and only the run person's pins; App-key runs follow the lane 5 memory switch (off means not offered).
- Receipt: unchanged; `load_skill vam-pages` already shows in the trajectory as a skill load.

## 6. Failure paths

| Case | What happens |
|---|---|
| Seed fails to write the skill | Session continues without it (logged); the agent behaves as today. |
| Guest can't read the advertised list | Skill hidden (fail closed, like other offered tools). |
| Agent revoked or rules change mid-run | Advertised list shrinks at the next call; a later `page_publish` is denied as today. |
| Space deleted | Pages and pins go with it (unchanged); the `pages` kind returns an empty list. |
| App tap on Refresh every morning but the schedule is refused or denied | The agent replies that it couldn't schedule; nothing else changes. |
| Old Squrell-App | Ignores `offers`; Pin still shows. |
| Squrell PA still carries `squrell-pages` | Both skills listed until HP4; harmless, the catalog shows two lines. |

## 7. What it changes in existing designs

| Item | Effect |
|---|---|
| Pages lanes 1 to 6 (page protocol, Blocks, pins, apps) | Builds on, used as is. |
| `outbox.card` payload (PG-R21) | Extends: `offers` field (approved P1). |
| Skill seeding (`hsp_store::seed_hsp_skills`, `mcp_registry::seed_mcp_skills`) | Extends: one more host-seeded skill. |
| Prompt pages section behind a harness switch (Pages and cards first cut) | Deviates, deferred: the catalog line does the nudge; a prompt section waits for a benchmark row (decision 3). Within approved scope, recommended. |
| Memory tool kinds (M-lane) | Extends: `pages` kind (approved N3, second cut). |
| App switches (lane 5) | Builds on: follows the advertised list, no new switch. |
| squrell-pa listing skill `squrell-pages` (PP-R1 to R8) | Replaced by the built-in skill in HP4. |

## 8. Phases

1. **HP1 Built-in pages skill**: every agent that may publish gets `vam-pages` (rubric, rules, Blocks reference, app outline), hidden when `page_publish` isn't offered; better `page_publish` description. Size S to M. Depends on nothing.
2. **HP2 Refresh offer**: `offers` on page card events; Squrell-App draws "Refresh every morning" that sends a chat message. Size S. Depends on HP1 (VAM), Squrell-App lane branch.
3. **HP3 Pages memory kind**: the agent can list the person's pages and pins to update, not duplicate. Size S. Depends on HP1.
4. **HP4 Retire the PA copy**: the next squrell-pa version after 1.5.0 drops `squrell-pages` once nodes run HP1; the app-building guidance 1.5.0 adds (marketplace PR 37) is folded into `vam-pages` in HP1. Size S. Depends on HP1 released and node rollout.

Later, tracked: prompt pages section with a benchmark row; host check that numbers in documents, decks and apps match the thread; `page_check` before publish and a look at the render; more offers ("Open as page", "Share"); apps suggested from repeated asks (gap notes).

## 9. Questions

1. Skill id `vam-pages`, host copy wins over a package skill of the same name? **Recommended: yes.**
2. Defer the prompt pages section (behind a switch, off by default) and rely on the catalog line? **Recommended: yes**, a switch that is off does nothing until a benchmark row; tracked as later.
3. "Refresh every morning" sends a normal chat message so the agent uses `schedule_create`, which asks first, instead of the app creating a schedule itself? **Recommended: yes**, no new route.
4. Blocks reference inline in `SKILLS.md`, app detail in a side file? **Recommended: yes**, cards are the common case; the reference text is taken from `spec/page/blocks/reference.md` at build time so it never drifts.
5. Keep `page_publish` decided per agent (listing rules), not on for every agent by default? **Recommended: keep as is.** Turning it on by default would change a locked permission default and is Roshan's choice; not proposed.
6. HP3 in this lane now, or after the first release? **Recommended: build in this lane after HP2**, it is small and approved (N3).

## 10. Please confirm

Approved by the coordinator under the harness drive on 10 Dec 2026, all six questions as recommended. Next: `/spec` HP1.
