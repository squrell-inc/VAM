# Workstream: Assistant (memory, own sources, Teams)

```yaml
status: active
slug: assistant
current_phase: ME1
design: design/memory-every-agent.md, design/own-assistant.md, design/teams-connector.md
spec: spec/features/memory/, spec/features/assistant/ (and the same folders in vam-marketplace)
```

## Goal

Every agent remembers what a person tells it, the personal assistant fits its person, and agents work with Teams.
One lane, `feat/assistant`, in VAM, Squrell-App and vam-marketplace, with one release.

## Out of scope

As in the three designs and each spec.

## Locked decisions

As in the designs. Phases and their order are in the designs too.

## Phases

| Phase | What | Repo | Status |
|---|---|---|---|
| ME2 | All eight marketplace agents may search and save memory | vam-marketplace | verified 2026-12-27 (#51), not tagged |
| ME1 | Memory repairs: a correction replaces, a delete removes the words, a deleted Space takes its facts along | VAM | verified 2026-12-27 (#585, #586, WAVE3), not released |

### Phase ME2: All eight listings may search and save memory

**Spec:** vam-marketplace `spec/features/memory/2-all-listings-may-remember.md` (ME-R200 to ME-R206)
**Plan:** one wave, one pull request; approved by the coordinator 2026-12-27, inside the owner's approved spec

| Check | Result |
|---|---|
| `bun test tests` | 165 pass alone (`09dba2e`, before Chores), 179 pass on the lane (`b4a0e2e`) |
| ME-R201, the eight `agent.json` compared with `main` `a3a172d` | 15 new rules and the settled text, nothing else |
| ME-R204, released rc.10 `vam`: `catalog validate .`, `connector validate .` | the same output before and after: 34 artifacts ok, 0 errors, 20 older warnings |
| ME-R205, real listings, node built from `v0.1.0-rc.10`, process guests, mock model | pass, see below |

ME-R205 in detail:

- Each of the eight: both tools offered, a preference saved with no card, found in a new chat with the same agent.
- The same search with another of the eight finds nothing.
- A schedule and a report turn of Squrell PA, and a hand-off to the Executive assistant: the save is refused with
  `memory_scope_refused:`, the search finds the earlier fact.
- Without the memory service: `remember` isn't offered, `memory` has no kind `personal`, all eight runs end well.

Not run: a real model (ME7), a microVM.

**At the release**

- [ ] Settle each listing's version. Squrell PA is 1.10.0 on the lane (1.9.0 is Chores); a release of 1.7.1 first is possible.
- [ ] Squrell PA waits for nodes with Chores. The other seven run on rc.10 nodes.
- [ ] Tag the eight listings one by one, each with a second owner's yes.

**Team checklist: ME2**

Setup: a node with the memory service (`vam node init --broker memory`), the listings updated, a new workspace.

1. Tell the Notion assistant "I like short answers". **See:** it says that it saved this, and shows no card.
2. Start a new chat with it and ask what it knows about how you like answers. **See:** it names the preference.
3. Ask the Box assistant the same. **See:** it doesn't know.

### Phase ME1: Memory repairs

**Spec:** `spec/features/memory/10-repairs.md` (ME-R100 to ME-R117), approved by the owner 2026-12-27
**Plan:** four waves, approved by the owner 2026-12-27

| Check | Result |
|---|---|
| The eight new scenarios and the 27 others that use the memory service, process guests, mock model | pass |
| `cargo test -p vam-memory --lib` | 212 pass |
| `cargo test -p vam-orchestrator --lib` for memory, host tools, suspend, app retention, broker store | pass |
| `cargo test -p vam-e2e`, `vam-e2e check`, clippy, `cargo fmt` | pass |
| A forget at 20,000 messages with 1536-number vectors (180 MB), release build | 1.3 s, goal 2 s |

Not run: a real model or embedding provider (ME7), a microVM, the other crates' tests, the smoke scenarios.

**At the release**

- [ ] The manifest has a fourth tool, so each node approves the memory service once more (`vam upgrade` does it).
- [ ] The first start cleans each tenant's file once and needs free disk space of about the largest file.
- [ ] Going back needs a copy of the service's state folder from before.

**Left for later (M12)**

- A delete rewrites the tenant's whole file while other calls wait, so it takes longer as the file grows.
- Spaces deleted before the upgrade keep their facts: vamd has no list of them.
- A save that is on its way at the very moment its deleted Space is erased can stay until it expires.
- The pinned brief hook does not finish an unfinished removal; every other call does.

**Team checklist: ME1**

Setup: a node with the memory service (`vam node init --broker memory`), an agent that may use `remember` and `memory`.

1. Say "Remember that my reports go to Arun". Then: "They go to Meera now". **See:** it says it replaced the first.
2. In a new chat ask who gets your reports. **See:** Meera only.
3. Say "Remember that sales reports go to Arun", then "Remember that tax reports go to Arun". **See:** both are kept.
4. Say "Forget where my reports go". In a new chat ask again. **See:** it doesn't know, and doesn't find your old message.
5. On the node: `sudo grep -r Meera /var/lib/vam/brokers/memory`. **See:** nothing.
6. With `shared_app_memory: true` in the rules file, save a fact in a workspace of a shared App, delete that workspace, wait a minute and search for its words as in 5. **See:** nothing.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-27 | ME2 | Chores merged into the lane in vam-marketplace (`20fe214`), then ME2 (#51) |
| 2026-12-27 | ME1 | Real removal of words (#585), corrections and similar facts (#586), deleted Spaces and receipts (WAVE3) |
