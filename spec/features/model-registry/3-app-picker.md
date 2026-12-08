---
feature: Model records
code: MR
lane: model-registry (branch feat/model-registry in VAM and Squrell-App)
phase: MR3
title: Model picker shows records
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_at: 2026-12-07  # Squrell-App #72 (unit tests with the spec's names; mocked e2e green)
approved_by: coordinator for Roshan (owner), 2026-12-07, fast-track
design: design/model-registry.md (§4 "App" paragraph, §7 Squrell-App row, §8 MR3)
tracker: .cursor/workstreams/model-registry.md
new_routes: []      # reads GET /v1/models from MR1
changed_routes: []
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - The picker's list stays the allowlist from GET /v1/node/allowed-models (tracker locked 1)
  - GET /v1/models shape frozen by MR1 (spec 1, MR-R7, MR-R8); int64 prices may arrive as JSON strings
---

# MR3: Model picker shows records

## Intent

The chat model picker keeps listing the node's allowed models, and now shows each one's
provider, input and output price per million tokens, and a tools badge, read from
`GET /v1/models`. A disabled model is not offered. When the records can't be read (an older
node, or an error) the picker works exactly as today.

## Out of scope

- A model edit page, a usage screen, image-input badges (seeded records list text only).
- Any change to how the selected model is resolved or sent on a run.
- Any vamd change.

## Requirements

**MR-R32** WHEN the app loads models, THE SYSTEM SHALL read `GET /v1/models` alongside `GET /v1/node/allowed-models`, cache it the same way, and parse each record (`id`, `provider`, `modelName`, `displayName`, `prices` with `inputMicro`/`outputMicro` as numbers or numeric strings, `supportsTools`, `enabled`), dropping malformed entries.
Proves: Unproven (unit test: src/services/models.test.ts::parses model records and numeric-string prices)
Status: met

**MR-R33** WHEN `GET /v1/models` fails or answers 404, THE SYSTEM SHALL show the allowed models exactly as today, with no error shown for the records.
Proves: Unproven (unit test: src/components/chat/ModelSelector.test.tsx::falls back to names when records fail)
Status: met

**MR-R34** WHEN an allowed model has a record (matched by `modelName`), THE SYSTEM SHALL show its display name, its provider, its input and output price as dollars per million tokens (e.g. "$2.00 / $10.00 per 1M"), and a "Tools" badge when `supportsTools` is true; an allowed model with no record shows its name only.
Proves: Unproven (unit test: src/components/chat/ModelSelector.test.tsx::shows provider, price and tools badge from records)
Status: met

**MR-R35** WHEN an allowed model's record has `enabled: false`, THE SYSTEM SHALL leave it out of the picker and never pick it as the default.
Proves: Unproven (unit test: src/components/chat/ModelSelector.test.tsx::hides a disabled model)
Status: met

**MR-R36** WHEN a price is 0 for both input and output, THE SYSTEM SHALL show no price rather than "$0.00".
Proves: Unproven (unit test: src/components/chat/ModelSelector.test.tsx::shows no price for a free model)
Status: met
