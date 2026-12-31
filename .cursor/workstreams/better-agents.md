# Workstream: Better agents (agents lose fewer calls, and we can measure it)

```yaml
status: active
slug: better-agents
current_phase: 1
branch: feat/better-agents
design_docs:
  - spec/features/better-agents/1-repairs.md
```

## Goal

An agent no longer loses calls to VAM's own mistakes. Later phases add a test that can be trusted
and improve what agents do before a risky step.

## Out of scope

- See each phase's spec.

## Locked decisions

1. The workspace jail and the path rules stay as strict as they are today.
2. Errors are honest (design/harness.md, decision 5).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Phase 1 (BA1): five repairs

**Spec:** spec/features/better-agents/1-repairs.md (approved; set to verified at release)

- [x] One path rule on the node and in the machine, page publishing, reading a folder (BA-R100 to R106, R140)
- [x] Only allowed tools are named, the `propose_change` words, the order of a plan (BA-R110 to R130)

Not proven: a real machine, the pinned clippy, the docs build and the full workspace tests (the
release PR's CI).
