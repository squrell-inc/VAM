---
feature: judge-advisor
code: JA
lane: feat/judge-advisor
phase: JA4
title: Document reader
status: shipped
shipped: 2026-12-11
verified_at: 2026-12-11  # VAM #439 merge 11c037d (W0 + build folded); 4 scenarios active, CI green; spec review passed with notes
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z); documentReaderModel and the RA-R26/R27 change approved by Roshan 2026-12-10 18:07Z
approved_at: 2026-12-10
design: design/judge-advisor.md (sections 2, 3, 4, 5, 6, 7, 8 row JA4)
tracker: .cursor/workstreams/judge-advisor.md
depends_on: JA1 verified; JA2 and JA3 merged into the lane; read-anything RA2 on main
new_routes: []
changed_routes:
  - PUT and GET /v1/node/allowed-models gain optional `documentReaderModel`: approved by Roshan 2026-12-10 18:07Z (design question 5).
new_protocol:
  - None on the wire. `reader` becomes a role value on run_models and ReceiptModel.role (string field approved 2026-12-10 18:07Z).
approved_requirement_changes:
  - read-anything RA-R26 and RA-R27 change when a reader is set: approved by Roshan 2026-12-10 18:07Z (design question 5).
locked_decisions_relied_on:
  - H4: host document broker for scanned pages, backend chosen by the operator (first backend: a vision model through the inference broker).
  - Model records decide what a model reads (`input_modalities`, catalog `input_image`).
  - The guest is untrusted; images are checked on the host (RA-R24).
  - JA-R13: vamd decides which model serves a call.
---

# JA4: Document reader

## Intent

An operator can name one vision model as the node's document reader. A run whose model reads text
only is then offered `view_page`, and vamd turns each page image into text with the reader before
it reaches the run's model. Without a reader nothing changes.

## Out of scope

- A separate document broker (`brokers/vam-docs`), self-hosted VLM or Tesseract backends, OCR for
  vision models, region crops (later list).
- A per-agent or per-App reader; reader fallback; a reader for image generation.
- New routes, tables, events or built-in tools.

## Requirements

**JA-R29** WHEN an operator sends `documentReaderModel` on `PUT /v1/node/allowed-models` THE SYSTEM SHALL
store it when its record is enabled, reads `image` and makes text, and it is on the list; with an
empty (unrestricted) list it SHALL be refused (`documentReaderModel needs a published allowlist`).
`""` SHALL clear it and an omitted field SHALL leave it. A PUT whose new `models` drops the stored
reader SHALL be refused like a dropped default. Otherwise 400 naming `documentReaderModel` and
nothing saved. `GET` SHALL return it (empty when unset). A reader whose record is later disabled
or removed is dropped at the next run start (JA-R30).
Proves: an-operator-names-a-document-reader, a-bad-document-reader-is-refused
Contract: openapi PutOperatorAllowedModelsRequest, GetOperatorAllowedModelsResponse
Status: met

**JA-R30** WHEN a run starts and the node has a document reader whose record still passes JA-R29's
rule THE SYSTEM SHALL write it to host-only `inputs.model_roles.reader` (caller values replaced) and
`RolePlan` SHALL gain `reader`; WHEN the run's model entry has `input_image` false and the run has a
reader THE SYSTEM SHALL offer `view_page` in all three places that gate it today (the session tool
catalog `gate_image_tools`, broker step 3d, and `apply_image_gates`), so the guest offers it and the
PEP allows it. RA-R26 then applies only when no reader is set. A running session keeps its reader.
Proves: a-text-only-model-reads-a-page-through-the-reader
Status: met

**JA-R31** WHEN a request to a text-only model carries an image part and the session has a reader
THE SYSTEM SHALL, after the image check (RA-R24), send that image alone to the reader with a fixed
transcription prompt (no tools, output capped at 2,048 tokens, spend checked; the RA-R33
`image_rejected` retry does not apply) and replace the part with `[page text read by the document
reader, may contain errors]` followed by the reply, in place of the RA-R27 placeholder.
Proves: a-text-only-model-reads-a-page-through-the-reader; unit test of prompt, cap and placement
Status: met

**JA-R32** WHEN the same image appears again in the session (the guest resends history, so this is
the normal case) THE SYSTEM SHALL reuse the stored transcript, keyed by the sha256 that the image
check verified against the bytes, and make no reader call. The cache is shared across the
session's per-request broker clones (`Arc<Mutex<..>>`, like `FallbackHook`), holds at most 64
transcripts, and is dropped when the session ends.
Proves: a-text-only-model-reads-a-page-through-the-reader; unit test: N requests carrying one image make one reader call
Status: met

**JA-R33** WHEN a reader call fails, is refused by the spend pre-flight, or returns no text THE SYSTEM
SHALL send `[could not read this page]` for that part and carry on; nothing is guessed. A failed call
still writes a 0-token `reader` row. The scenario's mock reader returns an error.
Proves: a-failing-reader-says-it-could-not-read-the-page
Status: met

**JA-R34** WHEN a session makes reader calls THE SYSTEM SHALL record each on `run_models` and the
receipt as role `reader`, priced from the reader's record and charged to the run's budget, through
a role-usage callback on `with_roles`; the exchange observer and thread recorder never see reader
calls, so they never touch the thread log.
Proves: a-text-only-model-reads-a-page-through-the-reader; unit test of the usage callback
"The reader's record" is chosen as for any call: models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R12.
Status: met

## New scenarios (W0)

`an-operator-names-a-document-reader`, `a-bad-document-reader-is-refused`,
`a-text-only-model-reads-a-page-through-the-reader`, `a-failing-reader-says-it-could-not-read-the-page`.

## Notes for the build

- Scenario setup: `set-node: { allowedModels: [mock-model, claude-haiku-5-5], documentReaderModel:
  claude-haiku-5-5 }` (`mock-model` is text-only); mock replies `when: { model: claude-haiku-5-5 }`;
  steps copied from `a-text-only-model-is-not-offered-view-page`. `set-node` gains the key.
- The design's failure row says "view_page returns could not read this page": met by the
  `[could not read this page]` text in place of the image part.
- The reader call is made by vamd for a part it already checked; the guest never names it, so it
  needs no lane. Mock scripts pick the reader's reply by model name.
- RA-R26 and RA-R27 in `spec/features/read-anything/2-see-pages-and-images.md` get a one-line note
  pointing here; their text stays as the no-reader behaviour.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
