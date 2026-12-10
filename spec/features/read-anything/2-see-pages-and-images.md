---
feature: read-anything
code: RA
lane: feat/read-anything
phase: RA2
title: See pages and images
status: shipped
shipped: 2026-12-10
verified_at: 2026-12-10  # W0 VAM #400, build VAM #404 (W1+W2 folded); 4 scenarios active and green; spec review passed with notes, fallback gate fixed in #404
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z)
approved_at: 2026-12-10
design: design/read-anything.md (sections 2, 3, 4, 5, 6, 8 row RA2, 9)
tracker: .cursor/workstreams/read-anything.md (made at /build)
depends_on: RA1 verified; fix/harness-basics merged to main and main merged into feat/read-anything before the first RA2 wave
new_routes: []
changed_routes: []
new_protocol:
  - ChatMessage.images (proto field 5) and message ImagePart: approved by Roshan 2026-12-10 ("Yes, add the image part", design question 2).
locked_decisions_relied_on:
  - Harness decision 5, errors are honest; decision 6, the harness never loosens security (Cedar unchanged, view_page is action ReadFile).
  - Harness decision 7: model handling lives in the catalog entry, never in the loop (the image gate is a catalog field).
  - The guest is untrusted: the host checks every image part it is sent (AGENTS.md section 4).
  - Rendering runs in the guest only, never in vamd (design section 5).
  - Model records' input_modalities is the source of truth for what a model reads (design/model-registry.md).
  - Result cap 16 KiB and clearing every 8 rounds stay (harness L3, L4; context_window.rs:17).
---

# RA2: See pages and images

Notes: line numbers are VAM `main` at `0ae71a9` (rc.6); RA2 builds after `fix/harness-basics`
lands, which also changes `provider.rs` and `agent.rs`, so cite by function name in waves.

## Intent

A model that reads images can look at a PDF page or a picture file. A new built-in tool,
`view_page`, renders or loads the image in the guest and hands it back as an image part on the
tool message. The host checks the part, records it once, and encodes it for the provider. A
text-only model is never offered the tool and never sent an image.

## Out of scope

- Region crops, detail levels, several pages per call (later list).
- OCR, image descriptions for text-only models, the host document broker (lane 10, H4).
- Images from the person's message in the app (attachments still arrive as files the agent opens).
- Native PDF document blocks sent to a provider; images in model replies; image generation.
- Routes, receipt fields, app screens, benchmark rows.

## Requirements

**RA-R19** WHEN `view_page` is called with `path` of a PDF and `page` (default 1) THE SYSTEM SHALL
render that page in the guest with `vam-doc render` (PDFium) so its long edge is at most 1568 px,
cache it under `.vam/docs/<sha256>/img/p<NNNN>.png`, and return a tool message whose text is one
line, `Page N of <path>, <w>x<h> px.`, plus one image part.
Proves: an-agent-looks-at-a-pdf-page
Status: met

**RA-R20** WHEN `view_page` is called with `path` of a PNG, JPEG, GIF (first frame) or WebP of at
most 20 MiB THE SYSTEM SHALL decode it, scale it so its long edge is at most 1568 px, and return
the same shape of tool message (`Image <path>, <w>x<h> px.`).
Proves: an-agent-looks-at-a-picture
Status: met

**RA-R21** WHEN the guest builds an image part THE SYSTEM SHALL encode it as PNG when that is at
most 1 MiB, else as JPEG quality 85, refuse anything still over 2 MiB with `render_failed`, and set
`ImagePart { media_type, data, sha256 }` (sha256 of `data`) on `ChatMessage.images` (field 5).
Only `view_page` results carry parts; every other message leaves the field empty.
Proves: an-agent-looks-at-a-pdf-page; Unproven (unit test: encoder choice and the 2 MiB refusal)
Status: met

**RA-R22** WHEN `view_page` gets a non-image, non-PDF path, a page out of range, or a render that
fails or times out (same child limits as RA-R10) THE SYSTEM SHALL return `unsupported_type`,
`bad_selector` (naming the page range) or `render_failed`, with no image part.
Proves: an-agent-looks-at-a-pdf-page
Status: met

**RA-R23** WHEN `message_digest` (`vam-spec/src/compaction.rs:220`) hashes a message with image
parts THE SYSTEM SHALL include each part's media type and sha256 (not its bytes); a message with
no parts SHALL hash exactly as today, so existing threads and compaction hints stay valid.
Proves: Unproven (unit test: digest unchanged for a text-only message; changes when a part's sha256 changes)
Status: met

**RA-R24** WHEN the host broker receives a request with image parts THE SYSTEM SHALL check every
part: sha256 matches the bytes, media type is `image/png` or `image/jpeg`, size at most 2 MiB,
it decodes, its long edge is at most 1568 px, it sits on a `tool` message, and the request holds
at most 5 parts; WHEN any check fails THE SYSTEM SHALL refuse the request with the typed error
`image_invalid` naming the failed check, before the provider is called or the budget charged.
Proves: Unproven (unit test in vam-inference: each failed check refuses; a good part passes)
Status: met

**RA-R25** WHEN a model record's `input_modalities` contains `image` THE SYSTEM SHALL set the
catalog entry's code-only field `input_image` to true (false otherwise, and for entries with no
record); the built-in Claude entries SHALL carry true.
Proves: a-text-only-model-is-not-offered-view-page; Unproven (unit test: to_entry maps the field, model_records.rs:93)
Status: met

**RA-R26** WHEN the run's model entry has `input_image` false THE SYSTEM SHALL leave `view_page`
out of the tools sent to the provider, and a guest call to it SHALL be denied as a masked tool is
today; WHEN true it SHALL be offered like any built-in, under Cedar action `ReadFile`.
Proves: a-text-only-model-is-not-offered-view-page
Status: met
Note: when the node has a document reader, JA-R30 offers `view_page` to a text-only model (spec/features/judge-advisor/4-document-reader.md); this text is the no-reader behaviour.

**RA-R27** WHEN a request carries image parts and the run's model entry has `input_image` false
(a thread moved to a text-only model) THE SYSTEM SHALL send each such part to the provider as the
text `[image of <the tool message's first line> not shown: this model reads text only]`.
Proves: a-text-only-model-is-not-offered-view-page
Status: met
Note: when the run has a document reader, JA-R31 sends the reader's text in place of this note (spec/features/judge-advisor/4-document-reader.md); this text is the no-reader behaviour.

**RA-R28** WHEN the provider is Anthropic THE SYSTEM SHALL send the tool message as a
`tool_result` whose content is the text block followed by one `image` block (base64 source,
media type) per part; WHEN the provider uses the OpenAI-style chat body (OpenAI and open-weight
adapters) THE SYSTEM SHALL send the tool message's text, then one `user` message with an
`image_url` data URL per part, before the next assistant turn.
Proves: Unproven (unit tests on build_anthropic_body and build_openai_body_with: body shape per the providers' documented forms)
Status: met

**RA-R29** WHEN 5 image parts are live in the context THE SYSTEM SHALL answer a further
`view_page` with `image_limit` ("5 images are open; older ones clear at the next clearing, or ask
about what you have"); WHEN clearing runs (`clear_old_results`, every 8 rounds) THE SYSTEM SHALL
drop image parts before text results, leaving
`[image of page N of <path> cleared; call view_page again to see it]` on the message.
Proves: too-many-images-wait-for-clearing
Status: met

**RA-R30** WHEN a context-window or budget estimate counts a message with image parts THE SYSTEM
SHALL count each part as `ceil(w*h/750)` tokens (at most 1568 px long edge keeps it near 1,600).
Proves: Unproven (unit test: estimate grows by the formula per part)
Status: met

**RA-R31** WHEN the host thread recorder records a message with image parts THE SYSTEM SHALL store
each image's bytes once per thread, keyed by sha256, counted against the thread log quota, and
keep only media type and sha256 in the message record; Space erase SHALL remove them with the log.
Proves: an-agent-looks-at-a-pdf-page (thread record holds one image entry); Unproven (unit test: two messages with one sha256 store it once; quota counted)
Status: met

**RA-R32** WHEN an approval checkpoint or a compaction summary is built from messages with image
parts THE SYSTEM SHALL replace each part with the cleared pointer of RA-R29, so checkpoints never
carry image bytes.
Proves: Unproven (unit test: checkpoint JSON of a thread with an image holds the pointer and no base64)
Status: met

**RA-R33** WHEN the provider rejects a request because of an image THE SYSTEM SHALL return a typed
tool error to the guest, which replaces that part with the RA-R27 style note
(`[image ... not accepted by the model]`) and retries the request once.
Proves: Unproven (unit test with a mock provider error naming the image)
Status: met

**RA-R34** WHEN the rootfs is built THE SYSTEM SHALL include PDFium from a pinned prebuilt release,
checked by sha256, for each guest target (x86_64 and aarch64), usable by `vam-doc` only, with its
BSD-3 notice in `NOTICE`; the first wave SHALL settle linking with the static musl guest (static
PDFium or a separate render binary) and record the size added in this spec's change table.
Proves: Unproven (CI rootfs build; a missing or mismatched sha256 fails the build)
Status: met

**RA-R35** WHEN a card or a `pages` read reports a page with no text layer (RA-R9) THE SYSTEM SHALL
add `Use view_page with page=N to look at it, if you have that tool.`
Proves: an-agent-looks-at-a-pdf-page
Status: met

## Scenarios this phase adds

All `needs: process` with the mock model, fixtures from RA1's folder, `guards` on
`vam:crates/vam-runtime/src/primitives.rs`, `vam:crates/vam-inference/src/provider.rs`,
`vam:crates/vam-doc` and `vam:proto/vam/v1/inference.proto`. The mock model record used by the
first three reads images; the fourth uses one that does not.

- `an-agent-looks-at-a-pdf-page`: a 2-page PDF whose page 2 is image-only. The card says page 2
  has no text and names `view_page`; `view_page page=2` returns `Page 2 of chart.pdf,` with
  sizes; the thread record holds one image entry; `page=5` gives `bad_selector`.
- `an-agent-looks-at-a-picture`: a 3000x2000 PNG comes back as `Image photo.png, 1568x1045 px.`;
  a text file given to `view_page` gives `unsupported_type`.
- `too-many-images-wait-for-clearing`: six `view_page` calls; the sixth answers `image_limit`.
- `a-text-only-model-is-not-offered-view-page`: with a text-only model record the run's tool list
  has no `view_page`, a scripted call to it is denied, and a thread that had an image earlier
  (model switched) sends the "not shown: this model reads text only" note.

## Later, tracked

- One short paid check (Haiku 5.5, one `view_page`) of the Claude image body shape on the real
  API. Optional; paid checks run on Roshan's Mac and only on his word. Unit tests (RA-R28) cover
  the shape in this phase.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | RA-R19, R34 | A | pending (coordinator) | W1+W2 (feat/read-anything) | Linking settled: PDFium runs in a separate glibc binary, `vam-doc-render <page>` (crate `vam-doc`, feature `render`, `libloading` 0.8 opens `libpdfium.so` from its own directory, then `/usr/local/lib/vam-doc/libpdfium.so`), so `vam-doc` stays static musl. PDFium is the bblanchon/pdfium-binaries glibc build `chromium/8206` (PDFium 161.0.8206.0), pinned in `scripts/base/pins` by sha256 for x86_64 (`pdfium-linux-x64.tgz`) and aarch64 (`pdfium-linux-arm64.tgz`) and fetched and checked by `scripts/base/fetch-pdfium.sh` (a mismatch fails the build). `scripts/build-rootfs.sh` installs it on the standard (glibc) base only; it builds x86_64 images only today, so the aarch64 pin waits for an aarch64 rootfs. The minimal (musl) base and a missing renderer answer `render_failed: page rendering is not available on this image`. Size added: `libpdfium.so` 8.2 MiB (8,559,328 bytes, x86_64) plus `vam-doc-render` 0.5 MiB (544,528 bytes, release-guest, x86_64-linux-gnu, needs glibc 2.34 when built on this host; the trixie base has 2.41) plus 0.2 MiB of licence texts. The BSD-3 notice is in `NOTICE`. |
| 2026-12-10 | RA-R19, R20, R21 | A | pending (coordinator) | W1+W2 (feat/read-anything) | Build notes, no new behaviour: picture files are decoded by a second `vam-doc` subcommand, `vam-doc image` (same child limits as RA-R10), so decoding untrusted images never runs in `vam-runtime`; image crate `image` 0.25 with only `png`, `jpeg`, `gif`, `webp` (guest) and `png`, `jpeg` (host check, `vam-inference`), `base64` 0.22. A page cached as JPEG (over 1 MiB as PNG) is kept as `img/p<NNNN>.jpg`. The `vam-doc` release-guest binary grows from 2.4 MiB to 3.0 MiB (3,167,080 bytes, host x86_64-linux-gnu build; it compiles with the default features, and only `vam-doc-render` calls `libloading`). |
| 2026-12-10 | RA-R24, R31 | A | pending (coordinator) | W1+W2 (feat/read-anything) | Build notes: the broker's request reassembly limit grows from 10 MiB to 16 MiB so five 2 MiB parts (base64 on the wire inside protobuf bytes, so raw) fit beside the context. Image bytes are stored in the workspace's prompt store (`prompts/<sha256>.image`), once per sha256, counted against the same workspace log quota, removed with the workspace tree on Space erase; the thread log's tool result keeps an `image` part with only sha256 and media type. |
