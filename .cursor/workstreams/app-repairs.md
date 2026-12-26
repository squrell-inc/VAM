# Workstream: App repairs

```yaml
status: shipped
slug: app-repairs
current_phase: AR1
spec: spec/features/app-repairs/1-app-repairs.md
```

## Goal

The Share window stops promising what apps cannot do, a page that cannot open tells its owner why, and the
agent's app guide shows an app that keeps opening. Lane `fix/app-repairs` in VAM and Squrell-App.

## Out of scope

As in the spec.

## Phases

### Phase AR1: App repairs

**Depends on:** none
**Plan:** approved 2026-12-24 (Roshan, decision card "Start both parts")
**Exit:** AR-R1 to AR-R15 `met`, the three scenarios active and green.

**Scenario delta**

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `an-app-page-that-cannot-open-tells-its-owner-why` | new | process (VAM) | a counter app with no `schema`, whose handler drops `headline` | AR-R4 |
| `an-app-cannot-be-shared-with-people-yet` | new | Desktop Web, vamd mocked (Squrell-App) | an app the person owns | AR-R1 |
| `a-page-that-cannot-open-shows-the-reason` | new | Desktop Web, vamd mocked (Squrell-App) | a 503 with a `reason` that holds `<b>` | AR-R10 |

No wave 0 pull request: the spec asks for one pull request per repo, so each wave's first commit is its
scenarios, red for the right reason.

**Items**

- [x] `AR-1.1` the VAM scenario, `pending`, red at the missing `reason`. Then active with AR-1.2. (AR-R4)
- [x] `AR-1.2` `page_publish.rs`: the read and draw functions return an error with two kinds, page fault and
  storage fault, in place of a `String`; its `Display` is today's text, so the log lines and
  `app_call_page.rs` do not change. `StoredAssets` and `PinnedFiles` remember a listed file that could not be
  read, and a remembered fault wins over what the check or renderer says (the checker also reads files, at
  `blocks/check.rs:1008`). `head_snapshot` tells absent or not JSON (empty) from unreadable (storage fault);
  over the size limit stays empty. A file the manifest does not list is a storage fault. A document's stored
  `clean.json` is not a page fault. (AR-R4, AR-R6)
- [x] `AR-1.3` `api/pages.rs`, `api/error.rs`: the 503 body gains `reason` for the owner only, cut to 1,999
  characters and "…"; the guard's outer error gives the fixed text; viewers and every other route keep today's
  body byte for byte. (AR-R4, AR-R5, AR-R7, AR-R8, AR-R9)
- [x] `AR-1.4` `docs/api/openapi.yaml` 503 on `GET /v1/pages/{id}`, regenerated SDK types. (AR-R9)
- [x] `AR-1.5` `skills/vam-pages/apps.md` and the tests in `pages_skill.rs`: schema, effects, the corrected
  sentence. Keep it at or under 7,300 bytes: `fix/chat-order` adds about 850. (AR-R13, AR-R14, AR-R15)
- [x] `AR-1.6` unit test: an app with a stored audience still reads as missing. (AR-R3)
- [x] `AR-1.7` the same spec-change rows in the share-links, artifacts-dashboard and harness-pages specs.
- [x] `AR-2.1` the two Playwright tests, red first. (AR-R1, AR-R10)
- [x] `AR-2.2` `ShareDialog.tsx` / `PageView.tsx`: the app text and the template text, no audience request.
  (AR-R1, AR-R2, AR-R3)
- [x] `AR-2.3` `usePageContent.ts`, `PageView.tsx`: read `reason` from the web error body and from
  `connectError.reason`, show it in place, keep it while a new load runs, no toast. (AR-R10, AR-R11)
- [x] `AR-2.4` `src-tauri/src/error.rs`, `vamd.rs`, `src/types/vam.ts`: optional `reason` on `unreachable`,
  set only from a 503 body. (AR-R12)

**Waves**

| Wave | Items | Turns green | Repo | Model | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|
| 1 | AR-1.1 to AR-1.7 | `an-app-page-that-cannot-open-tells-its-owner-why` | VAM | Sonnet medium (contract change; decides what is safe to show) | none | [x] | #519 (a4cbb49) |
| 2 | AR-2.1 to AR-2.4 | the two Squrell-App scenarios | Squrell-App | Sonnet low | none | [x] | Squrell-App #131 (fef5776) |

CI: none on lanes. Each wave runs its tests itself. One Sonnet medium read-only reviewer per pull request.

**Progress log**

| Date | Work | Scenarios | Fix cycles |
|---|---|---|---|
| 2026-12-24 | Wave 1 (AR-1.1 to AR-1.7) merged (#519) | 1 new green; 52 of 52 page, app and share scenarios green | 0 |
| 2026-12-24 | Wave 2 (AR-2.1 to AR-2.4) merged (Squrell-App #131); spec review: 15 of 15 met; phase verified | 2 new green; 30 of 30 mocked page, app, share and dashboard tests green | 0 |

**Checked at breakdown:** the to-do example with a schema passes the Blocks check and draws for the starting
data, `{}`, data with no `todos` and a row with only an `id`; without a schema it fails with `bad_path`.

**Questions**

- Answered 2026-12-24: an app snapshot over the size limit stays empty data, as today.

**Not run on the lane (CI does on the release PR):** the full workspace suite, the microVM lane, Mobile Web and
the other Playwright specs. No real desktop app or node was tried.

**At release:** `fix/chat-order` edits `apps.md`, `pages_skill.rs`, `page_publish.rs` and `app_manifest.rs` too.
Keep both sides, and check `apps.md` is at or under 8 KiB (6,103 bytes here).

**Team checklist (Phase AR1)**

Setup: the app needs only an app release. The reason and the guide need a VAM release and a node update.

1. Open an app you own and press Share. **See:** apps can't be shared with people yet, and no people or link.
2. Share the app as a template, press Share again. **See:** the text points to "Stop sharing".
3. Press Share on a document. **See:** today's window with people and Copy link.
4. Open a page that cannot be drawn, on web and desktop. **See:** "This page could not be opened." and why.
5. Ask an agent for a new app. **See:** its `page.json` has a `schema`.
