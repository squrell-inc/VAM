# Workstream: Tool use

```yaml
status: shipped
slug: tool-use
current_phase: TU3
design_docs:
  - design/tool-use-part-1.md
  - design/tool-use-part-2.md
  - design/tool-use-part-3.md
  - spec/features/tool-use/1-one-set-of-rules.md
  - spec/features/tool-use/2-clearer-tool-descriptions.md
  - spec/features/tool-use/3-honest-answers.md
branch: fix/tool-use (VAM only)
```

## Goal

Agents pick the right tool, say so when they can't do something, and get true answers from their tools.

## Out of scope

- New tools, routes, proto fields or permissions. Tool search defaults. Merging tools.

## Locked decisions

Do not re-litigate without editing this list.

1. A new default needs a benchmark result first (harness decision 3): the paid test TU4 runs before the
   release, on the owner's word.
2. The first system message keeps its bytes during a run (HB-R15, HB-R24). The held-back lines keep their
   words (TS-R4), and so do the other-threads texts (ET-R1, ET-R10).
3. The model is never told the names of blocked tools. The security check and approvals don't change.
4. Update the node and the guest image together (TU1 spec, P9).
5. Waves and the lane run no CI. Local tests are the gate; CI runs at the release to `main`.

## Status legend

`[ ]` not started, `[~]` in progress, `[x]` done

## Phases

- **TU1, one set of rules:** instructions v12. Built and verified 2026-12-24 (#525, #533).
- **TU2, clearer tool descriptions and an introduction:** built and verified 2026-12-24 (#535, #539).
- **TU3, clearer tool answers:** built and verified 2026-12-25 (#541).
- **TU4, paid before-and-after test:** the owner's decision, before the release.

### Phase TU1: one set of rules

**Spec:** approved 2026-12-24 (TU-R101 to TU-R123). **Plan:** inside the spec, so it went ahead on 2026-12-24 under
the owner's delegation of 19:31 UTC. **Exit:** every requirement has its named proof green, docs are right.

**Scenario delta:** the three scenarios in the spec, all new, `needs: process`, mock model. None changed or retired.

**Items**

- [x] **TU-1.1** The three scenarios, `pending`, each red at its last step.
- [x] **TU-1.2** `instruction.rs`: the four sections, tool list and old sections out, facts read once, the newer of two
  files (R101 to R105, R107 to R116, R119). `templates/SYSTEM.md` v12 (R118).
- [x] **TU-1.3** `hsp_store.rs`: a broker's note is one line of names (R106).
- [x] **TU-1.4** `instruction_template.rs`: refresh to v12 with a new file (R117).
- [x] **TU-1.5** `harness.rs`: `v12`, `v11` read as `v12`, profile versions, digests (R120 to R123).
- [x] **TU-1.6** Docs named in the spec, `docs-features.yaml`, scenarios `active`, requirements `met`.

**Waves**

| Wave | Items | Turns green | Depends on | Status | PR |
|---|---|---|---|---|---|
| 0 | TU-1.1 | none (red for the right reason) | — | [x] | #525 |
| 1 | TU-1.2 to TU-1.6 | all three | 0 | [x] | #533 |

One build wave: the template version ties the node, the guest and the record together.

**Open questions:** none.

**Team checklist (at the release)**

- [ ] Update the node and build the guest image from the same release. A node with an old image leaves its agents
  without the lines on handling a failed tool.
- [ ] Open a workspace made before the update and check that `.vam/SYSTEM.md` says version 12.
- [ ] Ask an agent for something in a connected service without saying where, and see it look there first.
- [ ] The paid before-and-after test (TU4), if the owner wants it.

### Phase TU2: clearer tool descriptions and an introduction

**Spec:** approved 2026-12-24 (TU-R200 to TU-R215). **Plan:** inside the spec, so it went ahead on 2026-12-24 under
the owner's delegation of 19:31 UTC. **Exit:** every requirement has its named proof green, docs are right.

**Scenario delta:** the two scenarios in the spec, both new, `needs: process`, mock model, and one world piece
(`agent-that-only-edits-files`). None changed or retired.

**Items**

- [x] **TU-2.1** The two scenarios, `pending`, each red at its first look at the words.
- [x] **TU-2.2** `tool_words.rs`: the 12 texts with their pointers apart, settled from the offered tools (R200 to R208).
- [x] **TU-2.3** The reply tools say "them" (R209).
- [x] **TU-2.4** `instruction.rs`: the introduction, and both size limits (R210 to R214).
- [x] **TU-2.5** Docs named in the spec, MD-R13 and HH-R121 amended, scenarios `active`, requirements `met` (R215).

**Waves**

| Wave | Items | Turns green | Depends on | Status | PR |
|---|---|---|---|---|---|
| 0 | TU-2.1 | none (red for the right reason) | TU1 | [x] | #535 |
| 1 | TU-2.2 to TU-2.5 | both | 0 | [x] | #539 |

**Open questions:** none.

**Team checklist (at the release)**

- [ ] Build the guest image from the same release as the node. With an old image, agents keep the old descriptions and
  get no introduction.
- [x] When this lane meets `feat/agent-apps` (done 2026-12-26), give `page_publish` a line on `use_app` and `try_app`, make both follow
  the pointer rule, and measure the sizes again.

### Phase TU3: honest answers

**Spec:** approved 2026-12-24 (TU-R300 to TU-R334). **Plan:** inside the spec, so it went ahead on 2026-12-24 under
the owner's delegation of 19:31 UTC. **Exit:** every requirement has its named proof green, docs are right.

**Scenario delta:** the five scenarios in the spec, all new, `needs: process`, mock model. None changed or retired. The
mock Linear server now logs the arguments it is sent.

**Items**

- [x] **TU-3.1** The `read_file` crash reproduced by a test on unfixed code, then the five scenarios, `pending`.
- [x] **TU-3.2** How to read on, whole numbers, JSON answers (R320 to R332).
- [x] **TU-3.3** vamd: `tool_failure.rs`, one code for each kind of failure (R300 to R308, R333, R334).
- [x] **TU-3.4** The machine: `call_failure.rs` picks the words from the code; the readers follow (R309 to R319).
- [x] **TU-3.5** The review's findings, docs, scenarios `active`, requirements `met`.

**Waves**

| Wave | Items | Turns green | Depends on | Status | PR |
|---|---|---|---|---|---|
| 0 | TU-3.1 | none (red for the right reason) | none | [x] | #541 |
| 1 | TU-3.2 | four | 0 | [x] | #541 |
| 2 | TU-3.3 | none alone | 0 | [x] | #541 |
| 3 | TU-3.4, TU-3.5 | the last one | 2, TU2 | [x] | #541 |

All waves are commits of one PR, because no CI runs on the lane.

**Open questions:** none.

**Team checklist (at the release)**

- [ ] Build the guest image from the same release as the node. With an old image agents still stop on every failure, but
  read vamd's sentence behind "denied by security policy".
- [ ] Ask an agent for something a rule blocks and see the refusal and its fix line, as before.
- [ ] Ask an agent to read a long file to its end and see it go on from the offset in the note.

## Progress log

| Date | Phase | Note |
|---|---|---|
| 2026-12-24 | TU1 | Plan written and started |
| 2026-12-24 | TU1 | Built and verified: 23 of 23 requirements met. A plain agent's instructions go from 8,944 characters to about 3,100. Not run: microVM lane, the full workspace tests, real models |
| 2026-12-24 | TU2 | Plan written and started |
| 2026-12-24 | TU2 | Built and verified: 16 of 16 requirements met. A plain agent's instructions are 3,787 characters, 8,994 with its tools. Found: the `agent-plain` test agent has no rules, so it may publish pages. Not run: microVM lane, the full workspace tests, real models |
| 2026-12-25 | TU3 | Built and verified: 35 of 35 requirements met. Found and fixed in review: a hand-off cut off by a crash could say nothing was sent. Not run: microVM lane, about 300 other process scenarios, the full workspace tests, the musl build, real models |
| 2026-12-25 | TU1 | One rule corrected (#543): an agent checks first, and does not try again, when an answer says the call may have gone through |
| 2026-12-25 | lane | Merged feat/always-allow at 8950b94 (AA2: "Allow for this run" and `askEveryTime`). A pass for one call now goes into the ask_person, background and reply gates, and a failure there still says whose fault it is (TU-R300). Not run: CI, microVM lane, the full workspace tests, real models |
| 2026-12-25 | lane | The question card's schema moved from `ask_user`'s description to its `data` input, with one filled example. Haiku 5.5 on `tr2-route-ask`: 17 of 20 passed, 6 of 20 before; refused first calls 0, 11 before. The 3 left chose the route "do" first. Not run: microVM lane, the full workspace tests, other real models |
