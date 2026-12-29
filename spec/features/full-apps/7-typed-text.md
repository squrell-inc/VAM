---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA7 (size S), the part in VAM
title: Typed text stays when new data comes in
status: verified
verified: 2026-12-29   # unit tests and a trial in Chromium; not yet with a real node
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to typed text that stays, by name"
approved_at: 2026-12-29T12:23Z
design: "design/full-apps-small-app.md (approved 2026-12-29), section 2"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, Squrell-App]
new_routes: []
changed_messages: []   # `spec/page/bridge.schema.json` stays as it is
changed_requirements: [PL-R9, PL-R11, PL-R20]
id_range: FA7 uses FA-R180 to FA-R198 (FA-R199 stays free); all but FA-R186 are in Squrell-App's spec of the same phase
depends_on_specs:
  - page-live-update/1-rendered-page-and-render.md (PL-R8 to PL-R21), app-look/3-filter-and-pop-ups.md (AL-R302 to R304)
---

# FA7 in VAM: typed text stays when new data comes in

FA7 is about Squrell App, and its spec is there. Only this requirement changes a file of VAM, the page script `spec/page/runtime.js`.

## Intent

An app that refreshes by itself keeps what you are typing, as long as its version stays the same.

## Out of scope

Any other change in VAM. A new message or field between the page and the app around it.

## Requirements

**FA-R186** WHEN new data is swapped into a page with forms (`render`) THE SYSTEM SHALL put back what the person typed, chose or ticked and has not sent yet, with the cursor at its place, and the text in the search of a list with its effect. A form is found again by its action and the hidden values VAM drew in it, and a choice or tick also by its value, so nothing moves to another row or choice. If the form, field or choice is gone, its text goes too. A form counts as sent from the press on, until it is changed again. So after a press that worked it is empty, and after a refused one it keeps its text only until other data is drawn, as today.
Proves: runtime.test.ts "runtime.js typed text stays (FA-R186)": "keeps a text, a long text, a choice, a tick and a search with its effect, over more than one swap", "leaves what the person did not touch as the new data draws it", "follows rows and choices into a new order, and drops the text of a row or choice that is gone", "empties a form that was sent and worked, by either answer, and keeps the form beside it", "after a failed press keeps the text until other data is drawn, or for good once the form is changed again", "keeps what was changed again before a late answer says that the press worked", "keeps the cursor in the middle of a word, in the same row", "restores among exactly alike forms by place only while their number stays", "goes on when one restore step throws", "finds the search of a table again when the number in its id moves, and never writes a file input", "text that came back in a box still counts as typed there" (Squrell-App, which carries the same file)
Status: met

Tested in Chromium: today a swap empties every form. With about 30 lines more it keeps all of the above; choices in a new order were not tried.

## Delivery

One pull request with the script and a dated row in `page-live-update/1`. Squrell-App takes the same file, with its digest. Squrell App is released first.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | PL-R9, PL-R11 (page-live-update) | B | coordinator 2026-12-29 12:23Z | | A swap keeps what was typed and not sent (FA-R186) |
| 2026-12-29 | FA-R186 | B | coordinator 2026-12-29 12:27Z | | Forms that are exactly alike: if their number changes, what was typed in them goes, so that it never lands in the wrong one |
| 2026-12-29 | PL-R20 (page-live-update) | B | coordinator 2026-12-29 13:20Z | | After a swap the focus goes to the same field of the same form, and to no other form when that one is gone |
