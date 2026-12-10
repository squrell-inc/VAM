# Workstream: Read anything

```yaml
status: active
slug: read-anything
current_phase: RA2
branch: feat/read-anything
design_docs:
  - design/read-anything.md          # approved 2026-12-10
specs:
  - spec/features/read-anything/1-read-documents.md        # RA1, approved 2026-12-10 (RA-R1 to RA-R18)
  - spec/features/read-anything/2-see-pages-and-images.md  # RA2, approved 2026-12-10 (RA-R19 to RA-R35)
```

## Goal

The agent reads attached documents: `read_file` returns an outline card, then pages, slides,
parts or sheet ranges (RA1); models that see images look at a page or picture with `view_page`
(RA2). Done means both phases are released to `main` and nodes run the rebuilt guest image.

## Out of scope

- OCR or a host document broker (harness lane 10, H4); images for text-only models.
- CSV, HTML, EML through vam-doc (they stay on the text path); legacy `.doc`/`.ppt`.
- Routes, receipt fields, Squrell-App changes, benchmark rows.

## Locked decisions

Do not re-litigate without editing this list.

1. Parsing and rendering run in the guest only, never in vamd (design §5).
2. `vam-doc` is a separate binary run as a child process with 256 MiB and 20 s limits (RA-R10).
3. RA1 uses pure-Rust crates only; PDFium arrives in RA2 (design Q1, Q3).
4. No new route, table or receipt field; the only protocol change is `ChatMessage.images` in RA2
   (Roshan, 2026-12-10).
5. Images keep FU's binary line unchanged on `read_file` (RA-R14), so FU scenarios stay as they are.
6. RA2 starts only after `fix/harness-basics` is on `main` and `main` is merged into this lane.

## Phases

### Phase list (design §8)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| RA1 | Read documents | M | main | verified 2026-12-10 (VAM #391, #396) |
| RA2 | See pages and images | M | RA1, harness basics on main | not drafted |

### Phase RA1 — Read documents

**Spec:** `spec/features/read-anything/1-read-documents.md` (RA-R1 to RA-R18).
**Exit:** the five scenarios `active` and green on the process lane; spec unit tests green;
every RA-R1..R18 `Status: met`; rootfs build lists `/usr/local/bin/vam-doc`.

#### Code map (VAM `main` 0ae71a9)

- `read_file` `crates/vam-runtime/src/primitives.rs:286-340`; `binary_mime:437-478`;
  `MAX_READ_BYTES:19`; protected paths `:139-145`; `.vam` stays root `:411-420`; tool specs
  `builtin_tool_specs` (read_file entry near `:780`); `delete_file:534`; digest test
  `test_builtin_digest_constant`.
- Builtins run in the root runtime; child process with limits: reuse the process-group and
  timeout pattern in `crates/vam-runtime/src/exec.rs:374-540` (add `RLIMIT_AS` in `pre_exec`).
- Session start hook for the sweep: where the runtime first opens the workspace for a session
  (`agent.rs` session setup); `delete_file` calls the same sweep.
- Rootfs: `scripts/build-rootfs.sh:305-310` injects `vam-runtime` last; `vam-doc` goes in the same
  block (static musl, `release-guest` profile). Process lane: `scripts/e2e/run.sh:64` builds the
  guest crates; add `-p vam-doc` so the binary sits next to `vam-runtime` in `target/`.
- HTML converter in `brokers/vam-web/src/fetch/content.rs:420-441` is NOT needed in RA1 (HTML
  stays text).
- New crate `crates/vam-doc` (workspace member): lib (`probe`, `pages`, `sheet`) + bin (`card`,
  `pages`, `sheet`); `thiserror` errors, no `unwrap` in the lib; musl-clean.

#### Scenario delta

| # | Scenario | Change | Layer | Proves | Why |
|---|---|---|---|---|---|
| S1 | `an-agent-reads-an-attached-pdf-by-outline-and-pages` | new | process | RA-R1, R2, R5, R6, R7, R11, R15, R17 | 3-page PDF with bookmarks written by `write_file content_base64`; card (data line, "PDF", "3 pages", headings with pages); `pages=2`; `pages=9` → `bad_selector` naming 1-3; second card read served from cache (index entry). Today fails at the card `then` (binary line). |
| S2 | `an-agent-reads-a-word-file-and-a-deck` | new | process | RA-R1, R3, R14 | DOCX with Heading 1 and a table, 3-slide PPTX with notes, a non-Office zip. Today fails at the DOCX card `then`. |
| S3 | `an-agent-reads-a-spreadsheet-range` | new | process | RA-R1, R4 | XLSX with `Q3` (120 rows) and `Notes`; card lists both; `A1:C5` → 5 rows; `sheet=Q3` → 50 rows + pandas line. |
| S4 | `a-broken-or-locked-document-gives-an-honest-error` | new | process | RA-R8, R9, R10 | truncated PDF → `parse_failed`; encrypted PDF → `encrypted`; image-only page 2 → listed and "no text layer" line; run succeeds. |
| S5 | `a-deleted-document-leaves-no-parsed-copy` | new | process | RA-R12, R13 | read a PDF, `delete_file` it, `read_file` on its `.vam/docs/<sha256>/card.md` → file not found. |
| — | `an-agent-writes-a-binary-file-and-reads-its-type` | unchanged | process | RA-R14 | Must stay green with its `then` untouched. |

Fixtures: made once with Python (reportlab, pypdf for encryption, python-docx, python-pptx,
openpyxl, all present in the dev container) and kept under `e2e/world/fixtures/read-anything/`
with the generator script; scenarios inline them as base64 (each under 8 KiB). Unit tests named
by the spec: R5, R10, R11, R12, R13, R15, R16, R17, R18.

#### Waves

| Wave | Items | Turns green | Requirements | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| W0 | Fixtures + generator; S1-S5 as `pending` with `expectFail { step, class: product }` | none (red for the right reason) | all, as tests | Sonnet 5.5 low | 45 min | spec | `CI: scenarios=an-agent-reads-an-attached-pdf-by-outline-and-pages,an-agent-reads-a-word-file-and-a-deck,an-agent-reads-a-spreadsheet-range,a-broken-or-locked-document-gives-an-honest-error,a-deleted-document-leaves-no-parsed-copy` | [x] | #391 |
| W1 | RA1.1 `crates/vam-doc` lib + CLI: PDF text and bookmarks, DOCX parts, PPTX slides and notes, XLSX/XLS/ODS via calamine, cards ≤ 4 KiB, page/row 16 KiB stop, typed errors, no-text pages, deterministic output (R1-R5, R8, R9, R16, R18 at crate level); measure binary size and peak memory (48-page PDF, 5,000-row XLSX) into the spec change table. RA1.2 runtime: `read_file` selectors and routing (R1-R7, R14), child process limits and binary lookup (R10, R15), cache + index + modes (R11, R12), sweep at session start and on `delete_file`, 64 MiB cap (R13), schema (R17); rootfs injection and `run.sh -p vam-doc` (R15). Flip S1-S5 `active`, RA-R `met` | S1-S5 | RA-R1 to R18 | Opus 5.5 high (security-relevant parser isolation) | 2.5 h | W0 | same as W0 plus `tests=workspace` (new crate, Cargo.lock) | [x] | #396 |

One build PR (W1) instead of two to save CI (lane build tips); the reviewer runs on Sonnet 5.5
high because RA-R10/R12 are isolation requirements.

Cost: two PRs into the lane, fast tier plus five process scenarios each; W1 runs the workspace
tests once (Cargo.lock changes). No microVM lane needed for RA1 (no VM path change beyond the
rootfs script, which the release PR's lane covers).

#### Open questions (defaults taken)

1. PDF text crate: `pdf_oxide` (MIT/Apache); if it fails the musl build or the fixtures,
   `lopdf` + `pdf-extract`. Default: try `pdf_oxide` first, record the pick in the change table.
2. PDF headings come from the document outline (bookmarks) only; no font-size guessing in RA1.
   Default: yes (later list).
3. DOCX "parts" split at the nearest Heading style before 1,500 words, by word count of runs.
   Default: yes.
4. Encrypted with an empty user password (opens without asking): read it like any PDF. Default: yes.

## Progress log

| Date | Phase | Note |
|---|---|---|
| 2026-12-10 | RA1 | Tracker opened; design 2109bde, specs dcb7d0d on the lane; breakdown approved by the coordinator |
| 2026-12-10 | RA1 | W0 #391 merged (5 scenarios red at then.0). W1 #396 merged: 5/5 active and green plus the FU binary scenario unchanged, RA-R1..R18 met, spec verified. PDF crate lopdf (pdf_oxide pulls ttf-parser, RUSTSEC-2026-0192). Review fixes in #396: link bypass of the .vam/docs write guard, parser fed the hashed bytes on a pipe, sweep never follows a linked .vam. One fix cycle on CI: calamine turns flate2 to zlib-rs workspace-wide, so the skill-deps gzip bomb bound moved from 2,000 to 4,096 bytes. |

### Follow-ups (RA1)

- Review LOWs left: `enforce_cap` never drops the entry just written (one parse can pass 64 MiB); `sweep` re-hashes every indexed source on each `delete_file`.
- musl build of vam-doc not measured in the container (target not installed); the release lane builds the rootfs.

### Team checklist (deploy, with the lane release)

- Rebuild the guest image (new /usr/local/bin/vam-doc, vam-runtime changed) and roll out vamd.
- After rollout: attach a PDF and an .xlsx in the Squrell App, ask the agent about page 2 and a sheet range; check it answers from the card and pages.
