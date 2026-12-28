# Design proposals

`design/` holds proposals for open or in-progress work only. What the node does today is in the
docs site (`docs/src/content/docs/`). When a design's work ships, its user-facing facts move into
the docs (with a short "Design notes" section where the reasoning is worth keeping) and the design
doc is deleted; git history keeps it. Trackers for active work are in `.cursor/workstreams/`.

Several docs below are partly shipped. Their shipped parts are trimmed as each workstream closes.

| Design | Open work | Tracker |
|---|---|---|
| [Agent experience](agent-experience.md) | Problem-led roadmap (problems P1–P14, epics E1–E8); machine images and Vamfile (E7 Phases 2–5); egress Phases 4–5. Shipped parts: drafts and versions, permissions as data, egress Phases 1–3. | `agent-experience`, `machine-base` |
| [Agent runtime](agent-runtime.md) | E10: effect journal (Phase 4), long work (Phase 5), memory (Phase 6). Phases 0–3 shipped. | `agent-runtime` |
| [Long work](long-work.md) | E10 Phase 5 design: park between turns, task budgets, background processes, timer waits, in-VM workers (slices 5a–5e). Build waits for the first Apps pilot. | `agent-runtime` |
| [Self-aware](self-aware.md) | Denials that carry their fix (S1), one-click agent version upgrade for a Space with minimal yank (S2), agent-proposed settings changes a human approves (S3), App version follow and bulk upgrade (S4). | `self-aware` |
| [VAM image](vam-image.md) | Curated bases and skill lockfiles (I1), image artifact and `imageRef` (I2), Vamfile Lite through the marketplace (I3), full Vamfile (I4, only for a blocked client). Builds on E7 in agent-experience. | `vam-image` |
| [Apps and Spaces](vam-apps-spaces.md) | Apps, shared Spaces, App authority, retention, per-App quotas, integrator kit (P0–P7; amendment 2026-11-28 against today's main). Space and thread ids and Credentials shipped (`hosted/triggered-runs`). | `apps-spaces` |
| [Connectors](connectors.md) | Real-tenant proof, installable connectors, more providers. Phases 0–4 built. | `connectors` |
| [Developer experience](developer-experience.md) | Packages and lockfile, `vam init`/`validate`/`dev`, signing, deployments (tracker Phases 3–11). | `developer-experience` |
| [Harness](harness.md) | Ablation grid, harness profiles per model class, recursive harnessing (H2–H4). H0 and H1 shipped. | `harness` |
| [Benchmark](benchmark.md) | Machine-off runs, business task set, on-vs-off table (B1–B3). B0 shipped (`runtime/benchmark-results`). | `harness` |
| [Isolation verify closeout](isolation-verify-closeout.md) | App-side version pin and model picker, member surfaces. Server side shipped. | `isolation-verify-closeout` |
| [Jig](jig.md) | Shipped basics only (`runtime/jig`); the larger E11 plan is a backlog line. | none |
| [Run receipt](run-receipt.md) | Phase 2: receipt surfaces (app view). Phases 1 and 3 shipped (`security/run-receipt`). | `run-receipt` |
| [Scenarios](scenarios.md) | UI layer and `--changed` selection (S4–S5); coverage appendix. The rest is in `architecture/testing` and `e2e/README.md`. | `e2e-scenarios` |
| [User identity](user-identity.md) | Phase 3 (proposed): one stored, unique namespace per user, kept across renames, with a migration that moves no draft. Phases 1 (self-service password change) and 2 (generated user IDs, case-insensitive email login names) shipped (`getting-started/users-and-roles`, `orchestrator/api`). | `user-identity` |
| [Release artifacts](release-artifacts.md) | Versioning, the manual release workflow, immutable tags, build matrix, provenance, install a node from a release with its brokers, `vam dock` and `vam upgrade`, one rc per milestone, final `v0.1.0`. Phases A, B, Final; Lima and Windows in the next release (`v0.2.0`). Approved 2026-11-17, restructured 2026-11-18; nothing built yet. | `release-artifacts` |
| [Agent access](agent-access.md) | Per-agent visibility, Add and Request, agent admins, enforced at agent admission in vamd; API, CLI, app. Proposed 2026-11-26; decisions A1–A9 approved by the owner 2026-11-27; built in Phases 0-5, release pending. | `agent-access` |
| [Skill list](skill-list.md) | Paged `GET /v1/skills`: released by default, own drafts on request with `catalog:write`. | `skill-list` |
| [Primary agent](primary-agent.md) | Part 1, My assistant: a primary agent per user with a node default, thread tree fields (`origin`, `children`, `author`), and `delegate_run` with report back (PA1–PA4). Approved 2026-12-02. Part 2 (Ask a colleague) has its own design. | `primary-agent` |
| [Ask a colleague](ask-colleague.md) | Primary agent Part 2: @ mentions, `ask_person` requests answered in the colleague's own thread with report back, and user display names (AC0–AC4). Approved 2026-12-05. | `ask-colleague` |
| [Schedule lifecycle](schedule-lifecycle.md) | Revoke state on the broker row, per-workspace dedupe, version per fire; creation stays in chat (work-outside-chat decision 5 unchanged). Built on the lane 2026-11-30 (W0 to W7); ships on the release to `main`, then this design is deleted. | `schedule-lifecycle` |
| [Memory layer](memory.md) | Parts 1 and 2: a small memory map in every prompt, a read-only `memory` tool (run and agents kinds), and agent discovery so `delegate_run` takes any usable agent (M1–M3). Approved 2026-12-07. | `memory` |
| [Personal and Space memory](memory-personal.md) | Part 3: the `vam.memory` broker, `remember`, personal and Space kinds, pinned brief, memory rules file (M4–M6). Approved 2026-12-07. | `memory` |
| [Inside the memory broker](memory-broker.md) | Event log, lobes, strength score and tiers, hybrid search with the org's embedding model, erase, replication, benchmark vs mem0 (M7–M16). Approved 2026-12-07. | `memory` |
| [Read anything](read-anything.md) | Harness lane 2: `vam-doc` in the guest, `read_file` outline cards and page or sheet ranges, a parse cache, then `view_page` and an image part on the wire (RA1–RA2). Approved 2026-12-10. | `read-anything` |
| [Tool search](tool-search.md) | Harness lane 12: `tools.deferred` switch, MCP connection tools held back and loaded with a `find_tools` built-in (TS1), then Claude's `defer_loading` and `tool_reference` so the cache holds (TS2). Approved 2026-12-10. | `tool-search` |
| [Private marketplaces](private-marketplaces.md) | A private github.com repo as a marketplace, read with a read-only key behind a node setting that is off by default (PM1 VAM, PM2 app). Changes D23. Approved 2026-12-26. | none |
| [Read earlier threads](read-threads.md) | Built-in `read_threads` for every agent: list, search and open the person's own earlier threads in the same Space, plus honest instructions when it is not available (ET1–ET2). Approved 2026-12-24. | none yet |
| [Always allow](always-allow.md) | "Always allow", "Allow for this run" and "Ask every time" on released agents, with reset; the agent raises its hand for riskier calls; one layout for decision cards (AA1–AA6). Approved 2026-12-24. | `always-allow` |
| [Clearer tools, Part 1](tool-use-part-1.md) | Agent instructions v12: one rule for choosing between a connected service and the workspace, one rule for missing or blocked tools, each tool described once, a size limit (TU1). Approved 2026-12-25. | none yet |
| [Clearer tools, Part 2](tool-use-part-2.md) | Twelve tool descriptions that say when to use a tool and what to use instead, and a 151-word introduction to VAM (TU2). Approved 2026-12-25. | none yet |
| [Clearer tools, Part 3](tool-use-part-3.md) | True reasons when a call fails, "Nothing was sent" only where vamd knows it, how to read on after a cut, whole numbers, JSON answers (TU3). Approved 2026-12-25. | none yet |
| [Models screen](models-screen.md) | Prices only from model records, a money limit per run as a node setting, and the Models screen in Squrell App (MS1–MS3). Approved 2026-12-24. | `models-screen` |
| [Voice input](voice-input.md) | A mic in the Squrell App chat box: sound through vamd to a hosted voice model, words fixed from the thread, price per minute on model records (VI1–VI5). Approved 2026-12-25 by the coordinator under the owner's delegation. | `voice-input` |
| [Keep the original run name](run-names.md) | An optional `origin` (run, time, seq) on thread log messages that are saved again, returned by the thread messages route and used by VAM's own log readers (RN1), then the app (RN2); a run stops and asks to retry when the thread's past can't be loaded (RN3). Approved 2026-12-24. | none |
| [Live answers](live-stream.md) | `reply.delta` on `GET /v1/stream`: the main answer shown while the model writes it, on web then desktop; tool calls read from plain text only when they name one of the run's tools (LS1–LS3). Approved 2026-12-24. | `live-stream` |
| [Agents check and use apps](agent-apps.md) | `try_app` presses an app's buttons on a throwaway copy, `use_app` reads a real app and presses its buttons as the agent, `askFirst` on buttons, lists of rows, "Fix this" in Squrell App (UA1–UA5). Approved 2026-12-24. | `agent-apps` |
| [Safe data for apps](data-sets.md) | Data layer Part 1: one history file per app, versions for 30 days, going back, real deletion (DS1–DS5). Approved 2026-12-24 by the coordinator under the owner's delegation. | `data-sets` |
| [A copy of app data elsewhere](data-copies.md) | Data layer Part 2: locked copies on storage the company owns, a recovery key, restore onto an empty machine (DS6–DS8). Approved 2026-12-24 by the coordinator under the owner's delegation. | `data-sets` |
| [Ask the data of an app](data-ask.md) | Data layer Part 3: read-only questions through `use_app`, notes on tables in `page.json` (DS9, built in `feat/agent-apps`; DS10). Approved 2026-12-24 by the coordinator under the owner's delegation. | `data-sets` |
| [Better looking apps: components and light loading](app-look-components.md) | 17 new Blocks pieces under `blocks/1`, only the style a page uses, the company font in Blocks pages, apps that fill their view, 15,000 elements for Blocks pages, a brand lock on the main button only (AL1–AL5). Approved 2026-12-27. | `app-look` |
| [Better looking apps: themes](app-look-themes.md) | Five company looks (`look`, `appAccents`, `ownThemes`, `motion` on `/v1/node/theme`), personal settings (`/v1/me/theme`), one `accent` line in `page.json`, the bridge message `look`; colours worked out in the Squrell App (AL6–AL9). Approved 2026-12-27. | `app-look` |
