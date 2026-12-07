# Workstream: Memory layer (Parts 1 and 2)

```yaml
status: active
slug: memory
current_phase: M1
design_docs:
  - design/memory.md
```

## Goal

A small fixed memory map in every prompt, one read-only `memory` tool (run and agents kinds),
and agent discovery, so an agent released today can be found and handed work today.

## Out of scope

Everything on the design's "Later, tracked" list (`design/memory.md` §8): `remember`, the
`vam.memory` broker, personal, Space and org memory, routing preferences, `request_access`,
search indexes, embeddings. No change to Ask a colleague.

## Locked decisions

1. Agent-runtime locked decisions apply, including 24 (self-knowledge served live).
2. No new API route, proto change or card type in M1 to M3 (scope, 2026-12-07).
3. Hidden agents look exactly like agents that do not exist.
4. `delegate_run` accepts any usable agent (scope Q3, Roshan 2026-12-07). Hint count (D2)
   pending with Roshan: one constant, 20 until he answers.

## Phases

| Phase | Name | Depends on | Spec | Status |
|---|---|---|---|---|
| M1 | Context contract | none | `spec/features/memory/1-context-contract.md` | [ ] |
| M2 | Agent discovery | M1 | `spec/features/memory/2-agent-discovery.md` | [ ] |
| M3 | Squrell PA and descriptions | M2 | `spec/features/memory/3-pa-and-descriptions.md` | [ ] |

## Progress log

| Date | Change |
|---|---|
| 2026-12-07 | Design approved; lane cut from `main` 4c354c1. |
| 2026-12-07 | Specs M1 (MC, 15), M2 (MD, 16), M3 (MP, 8) approved under the fast-track instruction; independent spec review passed with no blocking findings. |
