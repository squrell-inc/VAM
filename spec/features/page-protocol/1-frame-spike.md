---
feature: page-protocol
code: PF
lane: feat/page-protocol
phase: 1a
title: Frame spike and first hardening
status: shipped
shipped_at: 2026-12-08
approved_by: coordinator for Roshan (standing approval 2026-12-08 07:23Z)
approved_at: 2026-12-08T07:48Z
design: design/page-protocol.md on feat/page-protocol (sections 2, 4.5, 5, 6, 8 phase 1, 9 questions 8 and 12); https://claude.ai/artifact/KjXr2mSX9pQkEBcAa2793c
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - Squrell-App   # all code and the results table
  - VAM           # this spec only
new_routes: []
pending_owner_choices:
  - Design question 8: a Tauri print command, only if print() fails in a macOS frame (PF-R4 names it; not built here).
changed_routes: []
locked_decisions_relied_on:
  - A Page is plain HTML, CSS and assets in a locked sandboxed frame, with one runtime script we ship; no model-written script and no network from the frame (approved background, design section 1).
  - Frame sandbox is `allow-scripts allow-forms allow-modals`, never `allow-same-origin`, `allow-top-navigation*`, `allow-popups*` or `allow-downloads` (design 4.5).
  - The frame document is built by the app and loaded with an opaque origin; the design expects a `blob:` URL, the spike confirms it over `srcdoc` (design section 2).
  - Desktop detection keeps working with the global off: the app tests `__TAURI_INTERNALS__` beside `__TAURI__` (design 4.5; `src/App.tsx:148`, `:325`, `src/types/vam.ts:60`, `:423`).
---

# 1a: Frame spike and first hardening

Notes: line numbers are Squrell-App `main` at `d61e7f6`. "The three webviews" are read as Tauri's
three: WebView2 (Windows), WKWebView (macOS) and WebKitGTK (Linux), all on tauri 2.12.3.

## Intent

Prove, on each webview, that the locked frame works the way the page protocol needs: how the
document loads, which browser features work inside it, and that it cannot reach the app. Then
ship the two hardening steps that need no page code: the Tauri global off, and the web CSP in
report-only so a release in the field shows what would break.

## Out of scope

- The cleaner, `runtime.js`, `base.css`, bridge v1, `PageFrame`, the validator and link-out (1b).
- Theme tables and routes, bundled fonts, replacing the Google Fonts link (1b).
- Enforcing the CSP on web or desktop (1b). Desktop CSP is only checked here.
- A Tauri print command for macOS; if needed it is an owner choice (design question 8).
- Blocks compiler (1c). Any vamd change.

## Requirements

**PF-R1** WHEN the spike loads the same test page in each webview once as a `blob:` URL and once as
`srcdoc` THE SYSTEM SHALL record, per webview, whether `#id` links and `:target` resolve inside the
frame, and name the load method 1b uses.
Proves: Unproven (spike results table in the spike PR body; needs three real desktop webviews)
Status: met (Squrell-App PR 76)

**PF-R2** WHEN the test page runs in the chosen frame in each webview THE SYSTEM SHALL record
whether `popover`, `details name`, `:has()` and a `data:` WOFF2 font work.
Proves: spike results table, Squrell-App PR 76
Status: met (Squrell-App PR 76)

**PF-R3** WHEN a form in the frame is submitted under `allow-forms` and `form-action 'none'` THE
SYSTEM SHALL record, per webview, that the `submit` event reaches the frame script and that no
request is sent and the frame does not navigate.
Proves: spike results table, Squrell-App PR 76
Status: met (Squrell-App PR 76)

**PF-R4** WHEN the frame calls `print()` THE SYSTEM SHALL record per webview whether a print
dialog opens, and where it does not, name the fallback the spike recommends.
Proves: spike results table, Squrell-App PR 76 (macOS: no dialog; fallback Tauri print command, design question 8)
Status: met (Squrell-App PR 76)

**PF-R5** WHEN a script in the frame tries to reach Tauri IPC (`__TAURI_INTERNALS__`, `__TAURI__`,
`window.parent` globals, `http://ipc.localhost`) THE SYSTEM SHALL record, per webview, that every
attempt fails.
Proves: spike results table, Squrell-App PR 76
Status: met (Squrell-App PR 76)

**PF-R6** WHEN the parent page has a CSP whose `script-src` holds `'sha256-<runtime>'` THE SYSTEM
SHALL record, per webview, that the blob frame inherits it: an inline script with that hash runs
and any other inline script is blocked.
Proves: spike results table, Squrell-App PR 76
Status: met (Squrell-App PR 76)

**PF-R7** WHEN the desktop app runs with the desktop CSP from design 4.5 (web policy plus
`ipc: http://ipc.localhost` in `connect-src`) set as a trial build THE SYSTEM SHALL record, per
webview, any view or call that breaks, because Tauri has no report-only mode.
Proves: spike results table, Squrell-App PR 76 (the policy is not shipped until 1b)
Status: met (Squrell-App PR 76)

**PF-R8** WHEN the desktop app is built THE SYSTEM SHALL have `withGlobalTauri: false` in
`src-tauri/tauri.conf.json` (`:13`).
Proves: Unproven (config line, checked in the wave PR diff; a unit test reading the config is fine)
Status: met (Squrell-App PR 75)

**PF-R11** WHEN the desktop app runs with the global off THE SYSTEM SHALL still sign in, open a
thread and open a connector page on each webview.
Proves: results table, Squrell-App PR 76 (Windows and Linux at boot level; full flow by the owner on macOS)
Status: met (Squrell-App PR 76)

**PF-R9** WHEN the web app is served by `nginx.conf` THE SYSTEM SHALL send
`Content-Security-Policy-Report-Only` with the web policy from design 4.5, without the runtime
hash, which 1b adds when `runtime.js` exists.
Proves: Unproven (CI step: `nginx -t` on the config, then a curl of `/` through nginx that checks the header is present and is report-only; Playwright runs on the Vite server, not nginx)
Status: met (Squrell-App PR 75)

**PF-R10** WHEN the spike PR is opened THE SYSTEM SHALL list every report-only violation seen in a
normal web session (sign-in, threads, connectors, Jig cards) so 1b can fix them before enforcing.
Proves: list in Squrell-App PR 76 body
Status: met (Squrell-App PR 76)

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | PF-R3 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | Squrell-App #76 | Read as "record per webview whether the frame stays put". WebView2 shows its blocked page after a blocked form-action (blob and srcdoc); 1b's runtime must preventDefault every submit. |
| 2026-12-08 | PF-R7, PF-R11 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | Squrell-App #76 | Proof method: CI cannot sign in to a node, so Windows and Linux are proven at boot level (global off, desktop detected, IPC answered, sign-in renders, trial CSP); the signed-in flow (sign in, thread, connector page) was run by the owner on macOS. Signed-in views under the enforced desktop CSP are re-checked on a built app in 1b. |
| 2026-12-08 | PF-R4 | A | Roshan approved the design recommendations 2026-12-08 09:05Z | Squrell-App #76 | macOS print() does nothing in the frame (two runs). Fallback: a Tauri print command for the frame document, built in 1b (design question 8). |
