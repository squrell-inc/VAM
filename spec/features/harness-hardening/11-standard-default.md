---
feature: harness-hardening
code: HH (HH11 uses HH-R110 to R119)
lane: fix/harness-hardening (follow-up branch after the rc.9 release)
phase: HH11
title: The `standard` profile and the default rule
status: draft
design: design/harness-hardening-part-5.md (sections 2, 4, 6; phase HH11)
depends_on: HH10 (winners named in bench/results/0.7.0-grid-report.md)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - A profile whose evidence is `pending` is never applied implicitly (harness locked decision 3).
  - A caller's named profile always wins (`default_harness_profile`).
  - Default rule change approved in the scope (Part 5, Roshan 2026-12-14).
---

# HH11: The `standard` profile and the default rule

## Intent

Make the switches HH10 proves into one profile, `standard`, and make it what a run gets when it
names no profile. If no switch wins, nothing about the default changes.

## Out of scope

- Switches the grid did not test (for example the triage pair `loop.triage` +
  `human.proposeChange` from the HH6 finding): a follow-up, so `standard` stays evidence-backed.
- `open-strong` and `open-small` (stay pending).

## Requirements

**HH-R110** WHEN at least one switch is a winner (HH-R104) THE SYSTEM SHALL list profile
`standard` 0.1.0 in `PROFILES`: `base` plus each winner's switch value, its digest pinned by
test, its evidence `bench/results/0.7.0.json`.
Proves: unit test `harness::tests::standard_is_base_plus_the_winners` (`vam-spec`).

**HH-R111** WHEN a run names no profile and its model's catalog entry gives no non-pending
profile THE SYSTEM SHALL resolve `standard` when its evidence is not `pending`, else `base`; a
named profile and a catalog profile keep winning as today.
Proves: unit tests in `run_context.rs`; scenario `run-with-no-profile-takes-standard` (receipt
`harness.profile` is `standard`).

**HH-R112** WHEN no switch wins THE SYSTEM SHALL add no profile and leave the default rule
unchanged; the report says so.
Proves: the HH10 report (no code).

**HH-R113** WHEN `standard` is the default THE SYSTEM SHALL keep every scenario that relies on
`base` switches green by pinning those switches in the scenario's chat harness (never editing a
`then`), and document `standard` in `design/harness.md` and the docs site.
Proves: CI scenarios and docs checks.
