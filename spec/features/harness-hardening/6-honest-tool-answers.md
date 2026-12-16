---
feature: Harness hardening
code: HH (HH6 uses HH-R60 to R69)
lane: harness-hardening (branch fix/harness-hardening)
phase: HH6
title: Honest tool answers
status: shipped (2026-12-16, release harness-hardening HH5-HH9 + HH12, v0.1.0-rc.9)
approved_by: Roshan (owner), decision card in thread "Spec clearer tool answers (HH6)", 2026-12-15 12:12Z, including the RA-R15 text change
approved_at: 2026-12-15
design: design/harness-hardening-part-2.md (sections 1, 2 logic steps 4 and 5, 4 tool rows, 5, 7 RA-R15 and RA-R34 rows, 8 HH6, 9 question 1)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 2)
tracker: .cursor/workstreams/harness-hardening.md (made at /build)
depends_on: HH5 (the `vam node check` command the answers point to)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - No new route, table, proto field or built-in tool in Part 2 (design sections 3 and 4).
  - The reader and renderer run in the guest only, as child processes of read_file and view_page (RA-R15, RA-R34); this phase changes only the words of their "missing" answers.
  - view_page is offered only when the run's model reads images or the run has a document reader (RA-R26, JA-R30); unchanged.
  - Error codes stay as they are (`render_failed`, RA-R22); only the text after the code changes.
  - Tool answers say what is missing, never where or how the node is set up (design section 5).
---

# HH6: Honest tool answers

Notes: line numbers are VAM `fix/harness-hardening` at `920b09d` (same as `main`).

## Intent

When a tool can't work on this node, the agent today gets a quiet fallback (a bare
"[binary file]" line or "not available on this image") and often reports that as success or
guesses. This phase makes those answers give the real, plain reason and point to
`vam node check`, so the agent can tell the user what is missing. It also writes down why triage
never picks the `unblock` route, as a finding, not a fix.

## Out of scope

- `vam node check` itself (HH5).
- Any change to when a tool is offered (RA-R26), to parsing or rendering, or to error codes.
- Suggesting `view_page` from `read_file` when it is offered (a separate idea).
- Any reason for tools other than `read_file` and `view_page` (web, schedule, notify, memory
  brokers report through HH5 only).
- Changing triage or the `unblock` route; HH6 only writes the finding.
- Squrell App screens.

## Requirements

**HH-R60** WHEN `read_file` reads a PDF, DOCX, PPTX, XLSX, XLS or ODS file and `vam-doc` is not
found (RA-R15's search order) THE SYSTEM SHALL return today's
`[binary file: <path>, <mime>, <n> bytes]` line followed by the line
`The document reader is not installed on this node. An admin can run vam node check.`, with or
without `pages`, `sheet` or `range`. (RA-R15 text change approved by Roshan 2026-12-15.)
Proves: Unproven (unit tests in `docs.rs`: `missing_binary_falls_back_to_the_binary_line` (line 1000) asserts binary line + newline + reason, plus one case with `pages` and one with `sheet`; process-lane guests always have the reader, so a scenario cannot remove it)
Status: met

**HH-R61** WHEN `view_page` is asked for a PDF page and the page renderer can't run, because
`vam-doc-render` is not found or the PDFium library is not found or can't be loaded, THE SYSTEM
SHALL return `render_failed (<path>): the page renderer is not installed on this node. An admin can run vam node check.`
in place of `page rendering is not available on this image`, with no image part. Both places that
say it today (`view_page.rs` line 160, and `render_main.rs` `unavailable()` line 49, which the
child returns as its own `render_failed` result) use one shared text, so the guest shows the code once.
Proves: Unproven (unit tests: `view_page.rs` with no renderer binary asserts the full answer; `vam-doc` test asserts `unavailable()` uses the shared text; the process lane always has both, so a scenario cannot remove them)
Status: met

**HH-R62** WHEN `view_page` is asked for a PNG, JPEG, GIF or WebP and `vam-doc` is not found THE
SYSTEM SHALL return `render_failed (<path>): the document reader is not installed on this node. An admin can run vam node check.`
in place of `image decoding is not available on this image`, with no image part.
Proves: Unproven (unit test: `view_page.rs` image with `VAM_DOC_BIN` pointing at a missing file, under the docs tests' env `guard()`)
Status: met

**HH-R63** WHEN `read_file` reads a PNG, JPEG, GIF or WebP (RA-R14) in a run whose host-advertised
tool list (the list the guest already reads at run start, `pep::list_advertised_tools`) does not
hold `view_page` THE SYSTEM SHALL add, after the image size line, the line
`No vision model is enabled for this run, so only the image size is shown. An admin can run vam node check.`;
WHEN the list holds `view_page` the answer SHALL stay as RA-R14 says. No new input, field or
protocol: the guest uses the list it has (an unreadable list is already treated as empty, so the
line is added).
Proves: a-text-only-model-is-told-why-it-cannot-see-an-image; an-agent-writes-a-binary-file-and-reads-its-type (existing, `then` unchanged)
Status: met

**HH-R64** WHEN any HH6 reason sentence is written THE SYSTEM SHALL name only the missing piece and
the `vam node check` command: no file path, environment variable, library or binary file name,
URL or version.
Proves: Unproven (unit test: each reason sentence of HH-R60 to R63, on its own and without the `<path>` or binary line before it, contains none of `/`, `VAM_`, `http`, `.so`, `vam-doc`, `pdfium`, or a digit)
Status: met

**HH-R65** WHEN HH6 closes THE SYSTEM SHALL have a written finding at
`design/harness-hardening-triage-unblock.md` (at most one page) that says, with file and line
references, where triage chooses a route, why `unblock` is never chosen in real runs, and one or
two fix options with size, in under 80 lines; it changes no code.
Proves: Unproven (document; the wave's spec review checks it exists, cites code, and the PR changes no triage code)
Status: met

## New scenarios (W0)

- `a-text-only-model-is-told-why-it-cannot-see-an-image`: `needs: process`, given
  `agent-with-file-and-view-tools` with the mock model record set to text only (as in
  `a-text-only-model-is-not-offered-view-page`) and no document reader; the agent writes a small
  PNG with `write_file` `content_base64` and reads it with `read_file`; `then` the tool message
  contains `No vision model is enabled for this run` and `vam node check`. The scenario sets the
  record to text only with the same `PUT /v1/node/models/mock-model` step and deletes it at the end. Guards:
  `vam:crates/vam-runtime/src/primitives.rs`, `vam:crates/vam-runtime/src/view_page.rs`.

No existing scenario's `then` changes: they use `contains`, and the new lines are only appended
(`an-agent-writes-a-binary-file-and-reads-its-type` is not offered `view_page`, so its image read now
gets the HH-R63 line too, which its `then` accepts). Unit tests with exact answers change: the
image tests in `primitives.rs` (lines 1584, 1590) state whether `view_page` is offered, and the
RA-R15 fallback test in `docs.rs` gains the reason line.

## Spec changes to earlier phases (declared, for Roshan's choice)

| Earlier requirement | Change | Class | Approval |
|---|---|---|---|
| RA-R15 | Last sentence becomes: "WHEN it is missing THE SYSTEM SHALL keep today's binary line for every type, followed by the reason line of HH-R60." | B (approved requirement text) | Roshan, 2026-12-15 12:12Z (decision card, HH6 spec thread) |
| RA-R22, RA-R34 | `render_failed` text names the missing renderer (HH-R61, R62); code unchanged | A | Design section 7 "Extends"; wording only |
| RA-R14 | One more line for images when `view_page` is not offered (HH-R63) | A | Design section 4 image row; adds a line, keeps the existing ones |

The RA-R15 text edit goes into `spec/features/read-anything/1-read-documents.md` in the same
commit as this spec's approval, with a line in that file's change table.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-15 | RA-R15 (read-anything 1) | B | Roshan | spec commit (no PR) | Missing reader adds the HH-R60 reason line after the binary line. |
