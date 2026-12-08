# Workstream: page-protocol (Pages lane)

Design: design/page-protocol.md. Plan: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB

### Phase 1a — Frame spike and first hardening

**Goal:** prove on Tauri's three webviews (WebView2 on Windows, WKWebView on macOS, WebKitGTK on
Linux, tauri 2.12.3) how the locked page frame loads and what works inside it, and that it cannot
reach the app. Ship the two hardening steps that need no page code: the Tauri global off, and the
web CSP in report-only.  
**Depends on:** nothing. Squrell-App lane `feat/page-protocol` at `d61e7f6` (same as `main`).  
**Spec:** `spec/features/page-protocol/1-frame-spike.md` on VAM `feat/page-protocol` (approved
2026-12-08 07:48Z, coordinator for Roshan; PF-R1 to PF-R11).  
**Plan:** not approved (breakdown below).  
**Exit:** W1 merged with its CI green (config test, nginx header step); the spike PR body holds the
results table with one column per webview for PF-R1 to PF-R7 and PF-R11, the load method 1b uses
(PF-R1), the print fallback (PF-R4) and the report-only violation list (PF-R10); every PF-R
`Status: met` or recorded as a finding for 1b.

**Code map** (Squrell-App `origin/feat/page-protocol`, `d61e7f6`)

- `src-tauri/tauri.conf.json:13` `"withGlobalTauri": true`; `:21-23` `"csp": null`. No
  `__TAURI__.` property is read anywhere in `src/`; every check is `"__TAURI_INTERNALS__" in window
  || "__TAURI__" in window` (`src/App.tsx:148`, `:325`, `src/types/vam.ts:60`, `:423`,
  `src/services/oauthDiscovery.ts:394`, `src/services/platform.ts:15-18`). So the flag flip is a
  one-line change plus a test.
- `nginx.conf`: one `server`; `location = /index.html` and the static-asset `location` each have
  their own `add_header`. **Gotcha:** nginx drops server-level `add_header` in any location that
  sets its own, and `/` and every SPA route reach `/index.html` through `try_files`, so a header
  added only at server level would be missing on exactly the HTML responses that need it. The
  header must be set in each location (or an included snippet) and the CI check must curl `/`,
  `/index.html` and a deep route. `Dockerfile` copies `nginx.conf` to `conf.d/default.conf` on
  `nginx:1.27-alpine`.
- `index.html:7-11` loads Google Fonts: under the web policy (`style-src 'self' 'unsafe-inline'`,
  `font-src 'self' data:`) these are expected report-only violations; 1b replaces them.
- CI: `.github/workflows/pr-tests.yml` on every PR (ubuntu-latest, 25 min): `yarn tsc --noEmit`,
  `yarn test` (vitest), Playwright Desktop Web over `E2E_SPECS` (mocked vamd, Vite dev server). No
  `cargo` in CI. `release.yml` builds Windows and macOS only on push to `main` (no Linux build is
  shipped). `deploy-vam-fe.yml` deploys the web build to EC2 through an SSM document on push to
  `main`.
- Desktop test hooks: `src-tauri/Cargo.toml` feature `e2e` (`tauri-plugin-wdio` and
  `tauri-plugin-wdio-webdriver`, `lib.rs:2473-2478`); the doc it names (`docs/e2e-mac.md`) is not
  in the repo and there is no WebdriverIO config, so it is not a working harness today.
- **Squrell-App is a private repo** (`gh api repos/squrell-inc/Squrell-App -q .private` = true):
  Actions minutes are billed, Windows at about 2x and macOS at about 10x the Linux rate.

**How the three webviews get tested (cheapest credible path)**

The cloud has no desktop, no Windows and no macOS. WebDriver is not needed: the spike page tests
itself and reports.

1. **One spike build of the real app** behind a cargo feature `frame-spike` (like `e2e`; never in
   a release build), built with a trial config (`--config src-tauri/frame-spike.conf.json`: the
   desktop CSP from design 4.5 and `withGlobalTauri: false`). On start it opens a harness window that
   runs every probe, then calls one Tauri command (`frame_spike_report`) that writes
   `frame-spike-<os>.json` and quits. The parent reaches IPC through `__TAURI_INTERNALS__`, which
   also shows the app still works with the global off. Using the real app (not a toy app) gives
   PF-R5 with the real capabilities and covers the PF-R7 and PF-R11 boot checks in the same build.
2. **A dry run in Chromium first, free:** the same harness page opens in Playwright Chromium on the
   PR's Linux CI (a spike spec, not in `E2E_SPECS`), so harness bugs are fixed before any paid run.
3. **A `workflow_dispatch`-only workflow** (`frame-spike.yml`, never on push or PR): matrix
   `windows-latest` and `ubuntu-latest` (`xvfb-run`, `libwebkit2gtk-4.1-dev`), `macos-latest` only
   when the input `macos: true` is set. Debug build, no bundle, `Swatinem/rust-cache`; uploads the
   JSON and a screenshot taken a few seconds after `print()` (PF-R4). Expected cost per dispatch:
   Windows about 15 min (about 30 billed minutes), Linux about 12 min.
4. **macOS on the owner's Mac (default), not a paid runner:** `yarn spike:frame` builds and runs the
   same feature locally and writes the same JSON; started through Remote Control, about 20 minutes
   of his machine. He also looks at the print dialog and runs the full smoke (PF-R11). A
   `macos-latest` dispatch (about 15 min, about 150 billed minutes) is the fallback if he cannot.

What each check proves:

| Req | Proved by | Where it runs |
|---|---|---|
| PF-R1 to R3, R5, R6 | Harness probes, results JSON per webview | CI dispatch (Windows, Linux), owner's Mac (macOS); Chromium dry run in PR CI |
| PF-R4 | Harness records `beforeprint`/`afterprint` and whether `print()` returns; screenshot | Same; on macOS the owner looks at the screen |
| PF-R7 | Spike build boots the main window under the trial CSP; an init script records `securitypolicyviolation` events and failed IPC on the sign-in screen | Boot check in the dispatch (Windows, Linux); owner's Mac uses the trial build for the full smoke and notes breaks |
| PF-R8 | Vitest test reads `src-tauri/tauri.conf.json` and expects `withGlobalTauri === false` | PR CI (`yarn test`) |
| PF-R9 | New `pr-tests.yml` step: `nginx -t` on the config in `nginx:1.27-alpine`, then curl `/`, `/index.html`, a deep route and one asset; each has `Content-Security-Policy-Report-Only` with the 4.5 web policy (no runtime hash) and none has an enforcing `Content-Security-Policy` | PR CI |
| PF-R10 | Spike Playwright spec on `vite preview` (built app, not the dev server, whose inline preamble would add false violations) adds the report-only header from `nginx.conf` to the document, drives the mocked sign-in, threads, connectors and a Jig card with the existing mocks, and lists every violation | Once, PR CI (Linux) or locally; list goes in the spike PR body |
| PF-R11 | Boot check: app detected as desktop, one existing read-only command answers through `__TAURI_INTERNALS__`, sign-in screen renders | Dispatch (Windows, Linux); full smoke (sign in, thread, connector page) by the owner on macOS |

**Scenario delta**

None. The phase changes no vamd behaviour and adds no user-visible flow in Squrell-App: the VAM
scenario catalog does not apply, and every requirement is Unproven by the spec (results table, PR
body, CI step, config test). The spike Playwright specs are capture tools, not scenarios, and do not
go into `E2E_SPECS`. So there is no Wave 0. `lane: no` for both waves (no VM path).

**Items**

- [x] **PF-1a.1** (W1; PF-R8): `src-tauri/tauri.conf.json:13` to `"withGlobalTauri": false`. Test
  first: `src/config/tauriConfig.test.ts::the desktop app ships with the Tauri global off` reads the
  JSON and fails on `true`. No other file changes (no code reads `window.__TAURI__.`).
- [x] **PF-1a.2** (W1; PF-R9): `nginx.conf` sends `Content-Security-Policy-Report-Only` with the
  4.5 web policy minus the runtime hash: `default-src 'self'; script-src 'self'; style-src 'self'
  'unsafe-inline'; img-src 'self' data: blob: https:; font-src 'self' data:; connect-src 'self'
  https:; frame-src blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`, in every
  location that serves the app (see the gotcha above). New step in `pr-tests.yml` ("nginx CSP
  header"), placed before Playwright: `docker run` of `nginx:1.27-alpine` with the config and a stub
  `index.html` and asset, `nginx -t`, then the four curls. Fails before (no header), passes after.
- [x] **PF-1a.3** (W2; PF-R1 to R6): harness under `spike/frame/` (out of the production Vite
  build): `harness.html` with its own CSP meta holding the hash of one test script; the test page
  built as a string with `#id` links, `:target`, `popover`, `details name`, `:has()`, a `data:` WOFF2
  font, a form, an IPC probe (`__TAURI_INTERNALS__`, `__TAURI__`, `window.parent` globals, `fetch` to
  `http://ipc.localhost`), the hashed inline script and one other inline script; loaded once as
  `blob:` and once as `srcdoc` in `sandbox="allow-scripts allow-forms allow-modals"` with the frame
  CSP from 4.5 (`form-action 'none'`). Results JSON: one key per probe, values `pass`, `fail` or
  `n/a` with a note. The tested inline scripts live only inside the frame document string, never in
  an HTML file, because Tauri adds hashes of inline scripts in bundled HTML to its CSP and would
  spoil the PF-R6 "other script is blocked" probe. Chromium dry-run spec
  `e2e/frame-spike.spike.ts` (not in `E2E_SPECS`).
- [x] **PF-1a.4** (W2; PF-R4, R5, R7, R11): cargo feature `frame-spike` in `src-tauri`: opens the
  harness window; command `frame_spike_report(json)` writes the file and exits; an init script on the
  main window records CSP violations, desktop detection and one IPC call for 10 s, then reports;
  `print()` runs last, after the report is written, so a blocking dialog cannot lose results.
  `src-tauri/frame-spike.conf.json` (trial desktop CSP: web policy with a test runtime hash, plus
  `ipc: http://ipc.localhost` in `connect-src`; global off). `package.json` script `spike:frame`.
  `cargo test` for the command's file writing, run locally and pasted.
- [x] **PF-1a.5** (W2; PF-R1 to R7, R11): `.github/workflows/frame-spike.yml`, dispatch only, matrix
  as above, `macos` input default `false`, 30 min timeout per job, artifacts kept 7 days.
- [x] **PF-1a.6** (W2; PF-R10): `e2e/csp-report-only.spike.ts` as in the table; the violation list
  (expected at least the two Google Fonts hosts) goes into the PR body.
- [x] **PF-1a.7** (W2; all): results table in the spike PR body, one column per webview, rows PF-R1
  to R7 and R11, links to the run artifacts and the owner's JSON; names `blob:` or `srcdoc` for 1b;
  names the print fallback where `print()` does nothing (if it is a Tauri print command, it goes to
  the owner as design question 8, not built here); copies findings for 1b into the tracker.

**Waves**

Squrell-App has no CI-tier parser: the `CI:` line names what the wave turns green; `pr-tests.yml`
always runs tsc, all of vitest and the mocked `E2E_SPECS`. Push once when ready, fixes batched in
one push, at most one re-run for an infrastructure failure. The desktop dispatch is run by the wave
agent at most twice (one first run, one after a batched fix), never per commit.

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Local check (once before the push) | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | PF-1a.1, 1a.2 | config test, nginx header step | PF-R8, PF-R9 | Squrell-App | Sonnet 5.5 low (one config line, one nginx header, one CI step in an existing workflow) | ~100K tokens, 45 min | approval | `yarn tsc --noEmit`; `yarn test`; the nginx step's script under Docker if available, else `nginx -t` in CI only | `CI: unit=src/config/tauriConfig.test.ts::the desktop app ships with the Tauri global off step=nginx CSP header` | [x] merged | Squrell-App #75 |
| 2 | PF-1a.3 to 1a.7 | results table complete | PF-R1 to R7, PF-R10, PF-R11 | Squrell-App | Sonnet 5.5 medium (Rust feature, TS harness, a new three-OS workflow; probes on a security boundary the plan cannot fully specify) | ~300K tokens, 150 min plus the owner's Mac run | 1 (needs the global off and the header) | `yarn tsc --noEmit`; `yarn test`; `npx playwright test e2e/frame-spike.spike.ts e2e/csp-report-only.spike.ts --project='Desktop Web'`; `cargo test --manifest-path src-tauri/Cargo.toml --features frame-spike frame_spike` (local, pasted) | `CI: spike=frame-spike.yml dispatch (windows, ubuntu; macos only on the owner's word) e2e=frame-spike.spike.ts,csp-report-only.spike.ts (run by name, not in E2E_SPECS)` | [x] merged | Squrell-App #76 |

**Order and cost.** W1 → W2. Two Squrell-App PRs, two PR CI runs, one or two desktop dispatches
(about 45 billed minutes each without macOS), and one owner session on his Mac. Paid macOS runner
only if the owner says so. No VAM code; the tracker and spec status lines change in one docs commit
at the close.

**Owner's part (W2).** About 20 minutes on his Mac through Remote Control: `yarn spike:frame`
(writes the macOS JSON), look at the print dialog, then the full smoke on the trial build: sign in,
open a thread, open a connector page; note anything that breaks under the trial CSP.

**Open questions** (each with a default)

1. **macOS results: owner's Mac or a paid `macos-latest` runner?** Default: the owner's Mac through
   Remote Control (free, and he must look at the print dialog anyway); one `macos-latest` dispatch
   only if he cannot.
2. **PF-R11 full smoke on Windows and Linux** needs a live node and a person; CI can only boot the
   app. Default: CI boot check (detection, one IPC call, sign-in screen) recorded as "boot only" for
   Windows and Linux; full Windows smoke goes on the team checklist at release (Windows is built and
   shipped by `release.yml`); Linux is not shipped, so boot only is enough. This narrows the spec's
   "on each webview", so it is a class A note in the spec changes table, approved by the coordinator.
3. **Spike build: real app behind a feature, or a separate toy Tauri app?** Default: real app behind
   `frame-spike` (one build covers PF-R5 with real capabilities plus the PF-R7 and R11 boot checks);
   a toy app compiles faster but proves less.
4. **Does the EC2 deploy use this `nginx.conf`?** The SSM document `DeployVamFrontend` is not in the
   repo. Default: assume yes (the `Dockerfile` copies it); the team checklist curls the live site for
   the report-only header after the release.
5. **Keep the spike code after 1a?** Default: keep `spike/frame/`, the feature and the dispatch
   workflow on the lane until 1b picks the load method, then delete them in 1b's first wave (the
   probes become 1b's `PageFrame` tests).
6. **Desktop trial CSP runtime hash** (no `runtime.js` exists yet). Default: the hash of the
   harness's test script stands in; 1b swaps in the real one.

**Phase close:** both PRs merged into the lane; spec PF-R lines set to `met` with the PR links;
findings for 1b (load method, print fallback, violation list, trial CSP breaks) copied into 1b's
section; no release (1a ships with 1b's lane release).

**1a CLOSED 2026-12-08** (Squrell-App #75, #76; spec verified). Findings for 1b:
- Load method: `blob:` (PP-R68). No webview follows native `#id` links in the frame; srcdoc goes to
  WebView2's blocked page when one is clicked. runtime.js handles `#id` clicks itself (PP-R39).
- Forms: WebView2 shows its blocked page after a blocked `form-action` (blob and srcdoc), so
  runtime.js must `preventDefault` every submit (proposed new 1b requirement).
- Print: frame `print()` opens a dialog on Windows and Linux; on macOS it does nothing. Tauri print
  command needed on macOS (design question 8; proposed new 1b requirement).
- IPC: sandbox, frame CSP and Tauri's invoke key hold on all three. WebView2 runs Tauri init scripts
  in every frame (`__TAURI_INTERNALS__.plugins`, `window.ipc`, `chrome.webview` visible), so the
  frame keeps `connect-src 'none'` and never gets `allow-same-origin`.
- CSP: only the Google Fonts link breaks (web and desktop). Signed-in views under the enforced
  desktop CSP were not proven on a built app: PP-R50's desktop check covers them.
- Keep `.gitattributes` LF for hashed scripts (Windows autocrlf changed the CSP hash).
- Seen in the owner's dev smoke, not frame or CSP findings: `Failed to fetch runs` / `Failed to create
  run` warnings while the reply still arrives; duplicate React key on the thread list.

### Phase 1b — Page protocol

**1b CLOSED 2026-12-08.** Waves W0 to W6 merged: VAM #346, #348, #353, #354, #355; Squrell-App #77, #78, #79, #80, #81. Spec `2-page-protocol.md` verified (PP-R11 at the release cargo deny gate; macOS print sheet checked with the owner at /release). Desktop check: Windows and Linux green in CI (stub vamd, signed in), macOS frame Ready with 0 violations on the owner's Mac. Owner-approved class B change: no `frame-ancestors`, `X-Frame-Options: DENY` on web (d3c29cf). Follow-up outside the lane: the desktop update check's S3 CORS refuses `tauri://localhost`.

**Goal:** vamd checks an agent's HTML page and returns a clean page or typed issues; org admins set
the theme and brand fonts through six new routes; the app shows a clean page in the locked frame
with our runtime, the org theme and bundled fonts, talks to it only through bridge v1, and enforces
the CSP on web and desktop.  
**Depends on:** 1a closed 2026-12-08 (Squrell-App #75, #76). VAM lane `feat/page-protocol` at
`1e58fa6`; Squrell-App lane `feat/page-protocol` at `9b8854d`.  
**Spec:** `spec/features/page-protocol/2-page-protocol.md` on VAM `feat/page-protocol` (approved
2026-12-08 09:50Z, coordinator for Roshan; PP-R1 to PP-R75, plus two proposed below).  
**Plan:** not approved (breakdown below).  
**Exit:** every wave merged with its CI green; the eight scenarios below `active` and green (three
VAM process scenarios in the VAM wave PRs' `CI:` runs, five Squrell-App titles strict-green in
`E2E_SPECS`); every PP-R `Status: met` (unit-proven ones with the named tests, PP-R11 at the release
PR's `cargo deny`, PP-R50 with the desktop results table in the W6 PR body).

**Pending spec changes** (proposed to the coordinator; each marked so it can be dropped without
breaking the plan. If dropped, delete the item lines that cite it.)

- **P1 (approved by the coordinator 10:29Z, in the spec)** PP-R68 reads "load it as a `blob:` URL" (1a finding). Dropped: PP-R68
  still points at 1a, which named `blob:`; no plan change.
- **P2 (approved by the coordinator 10:29Z, in the spec)** new **PP-R76**: WHEN a form in the frame is submitted THE SYSTEM SHALL
  have the runtime call `preventDefault` on it (WebView2 shows its blocked page after a blocked
  `form-action`). Proves: runtime.js unit test (jsdom) submit prevented;
  `an-action-in-a-read-only-page-is-refused-by-the-app`.
- **P3 (approved by the coordinator 10:29Z, in the spec)** new **PP-R77**: WHEN the app sends `print` on macOS desktop THE SYSTEM
  SHALL print the frame document through a Tauri print command (frame `print()` does nothing on
  WKWebView). Desktop IPC command, no HTTP route. Proves: Unproven (cargo test for the print
  document; the owner's Mac check recorded in the W6 PR). Also removes "A Tauri print command" from
  the spec's Out of scope.
- **P4 (approved by the coordinator 10:29Z, in the spec)** PP-R50's desktop check covers signed-in views (a thread, a connector
  page) on a built app on each webview.
- **P5 (raised by this breakdown, class A, recorded in the spec)** PP-R11 cannot pass as worded: the
  MPL-2.0 crates `lightningcss` pulls in are `lightningcss`, `lightningcss-derive`, `cssparser`,
  `cssparser-macros`, `cssparser-color`, `parcel_selectors` and `dtoa-short` (crates.io, checked
  2026-12-08; with `default-features = false, features = ["visitor"]`). Proposed text: "an MPL-2.0
  exception for the `lightningcss` crate family only (those seven crates)".
- **P6 (raised by this breakdown, class A, recorded in the spec)** PP-R49's Proves line moves into
  `an-org-admin-uploads-a-brand-font-and-members-fetch-it`, so the phase has eight scenarios, not
  nine (playbook §3: 3 to 8). Dropped: keep `a-font-the-theme-uses-cannot-be-deleted` as a ninth
  scenario in W0 and W1; nothing else changes.

**Code map** (VAM `1e58fa6`, Squrell-App `9b8854d`)

VAM:
- No `crates/vam-page`, no `spec/page/`. Workspace members `Cargo.toml:3-22`. `html5ever` 0.38.0
  and `markup5ever_rcdom` 0.38.0+unofficial already in `Cargo.lock:1462`, `:2107` (via `htmd`).
  **Gotcha (PP-R63):** `RcDom` drops source lines; html5ever reports them through
  `TreeSink::set_current_line`, so the cleaner needs a thin sink wrapper that records the line on
  each `create_element`. `lightningcss` (1.0.0-alpha.72) defaults pull `bundler`, `nodejs`,
  `sourcemap` (rayon, dashmap): use `default-features = false, features = ["visitor"]`.
- `deny.toml:28-31` holds the one MPL exception (`webpki-roots`); `[graph] all-features = true`.
  `cargo deny` runs only in `scripts/e2e/check-release-gate.sh:26-33` (PRs into `main`) and
  `release.yml:67`, not in the fast tier, so PP-R11 is proven locally in W2 and in CI at the
  release PR.
- Single-row pattern: `node_notify.rs:151-162` (table), schema init `workflow.rs:694`, routes
  `api/node_notify.rs:21-62` (GET/PUT, `require_idempotency_key` at `:62`, which checks presence
  only; there is no shared replay store, each route keeps its own), router merge
  `api/mod.rs:255`. Scopes `keys.rs:23` (`users:admin`), `node:read` in member, publisher and
  org-admin defaults (`:83`, `:96`, `:69`). Per-route body cap precedent: `api/images.rs:26`
  (`DefaultBodyLimit::max`); axum's default is 2 MB, so the font route needs its own limit to
  answer 413 itself. Audit: `workflow.rs:3061` `record_audit_event` (used at `api/mod.rs:3558`).
- Workspace read for `page_clean.rs`: `vam-storage/src/workspace_read.rs:136`
  `read_workspace_file_from_head(layout, ws, path, max_bytes)`.
- `docs/api/openapi.yaml:288` `/v1/node`; a change regenerates the TS SDK types
  (`sdk/typescript` `npm run gen`; CI `rust.yml:260` "Types match docs/api/openapi.yaml") and the
  route sweep test reads the paths (`tests/apps_api.rs:809`).
- e2e: `identity-request` (`crates/vam-e2e/src/identity.rs:146`) sends JSON bodies only and
  matches JSON fields only: no raw body, no content type, no response headers. The font scenario
  needs all three. Node-wide writes get a teardown (precedent: the default assistant,
  `e2e/README.md:490`). Pieces `org-administrator` (OrgAdmin, `users:admin`), `org-member`.

Squrell-App:
- No `src/pageframe/`, no `public/fonts/`. `index.html:7-11` Google Fonts link.
  `src/jig/specDigest.ts` + `specDigest.test.ts` are the vendoring pattern. vitest runs in jsdom
  (`vite.config.ts:129-133`), so runtime.js tests live here, on the vendored copy.
- `src-tauri/tauri.conf.json`: `withGlobalTauri: false` (1a), `security.csp: null`.
  `capabilities/default.json` grants plugins to `windows: ["main"]` only. `lib.rs:391` `vamd_get`
  returns `String`, so brand-font bytes on desktop need a bytes command. 1a spike code:
  `lib.rs:5-6`, `:2500`, `:2661` (`frame-spike` feature), `src-tauri/frame-spike.conf.json`,
  `spike/frame/`, `e2e/*.spike.ts`, `.github/workflows/frame-spike.yml` (dispatch, or the
  `run-frame-spike` PR label).
- `nginx.conf` sends report-only in every app location; `pr-tests.yml` step "nginx CSP header"
  asserts report-only and **no** enforcing header (flips in W6). `E2E_SPECS` in `pr-tests.yml`.
  Pending convention: `const pending = () => test.fail(!strict, "not built yet")` with a strict env
  switch (`e2e/my-assistant.spec.ts:20-29`); mocks with an allowlist and `expectNoUnmockedCalls`.
- **No page surface exists until lane 2** (no route shows a page, no card is a page). The five
  Playwright titles need a mount point: question 2.
- Squrell-App is private: Actions minutes are billed (Windows about 2x, macOS about 10x Linux).

**How the desktop checks get done (PP-R50, P3, P4)**

One dispatch-only workflow, reused from 1a: `frame-spike.yml` becomes `desktop-check.yml` and
builds the real app (debug, no bundle) with the real `tauri.conf.json` CSP and a `desktop-check`
cargo feature (replaces `frame-spike`): an init script on the main window records
`securitypolicyviolation` events, failed IPC and whether the page frame's runtime sent `ready`, for
each view it visits, then writes `desktop-check-<os>.json` and quits.
- **Windows and Linux (CI, one dispatch, at most two):** a small stub vamd started in the job
  (Node, serves the existing e2e fixture JSON for login, `/v1/me`, a thread and a connector page,
  and the theme) lets the app sign in; the script visits the thread, the connector page and the
  page-frame harness route (question 2). About 45 billed minutes per dispatch.
- **macOS (the owner's Mac, about 30 min through Remote Control):** `yarn desktop:check` builds the
  same feature; he signs in to his real node, opens a thread and a connector page, opens the
  harness page, and presses Print (P3: the print dialog shows the page). A `macos-latest` dispatch
  only if he cannot.

**Scenario delta**

| # | Scenario | Change | Layer | Given | Proves | Red for the right reason (W0) |
|---|---|---|---|---|---|---|
| T1 | `an-org-admin-sets-the-theme-and-every-member-reads-it` | new | VAM process | `org-administrator`, `org-member` | PP-R24, PP-R25 (PP-R23 by use) | `when.1` admin `PUT /v1/node/theme` answers 404, class `product` |
| T2 | `a-theme-that-breaks-the-rules-is-refused` | new | VAM process | `org-administrator` | PP-R26, PP-R58 | `when.1` expects 400 `InvalidContract` for a bad hex, gets 404 |
| T3 | `an-org-admin-uploads-a-brand-font-and-members-fetch-it` | new | VAM process | `org-administrator`, `org-member` | PP-R27, R28, R29, R44, R45, R46, R47, PP-R49 (P6) | `when.1` font PUT answers 404 |
| F1 | `a-page-shows-in-the-locked-frame-with-the-org-theme` | new | Squrell-App `e2e/page-frame.spec.ts`, Desktop Web, vamd mocked | theme with locked logo and brand, one brand font; fixture page naming it, with page CSS that tries to recolour links | PP-R16, R67, R68 (P1), R17, R41, R42 | no frame with the page's title on the harness route |
| F2 | `a-link-in-a-page-opens-only-after-the-app-confirms` | new | same | page with an `https:` link (`data-vam-href`) | PP-R19, R69, R70, R71 | no frame (as F1) |
| F3 | `a-bad-bridge-message-is-dropped-and-a-flood-stops-the-frame` | new | same | plain page | PP-R18 | no frame (as F1) |
| F4 | `an-action-in-a-read-only-page-is-refused-by-the-app` | new | same | page with a `data-vam-action` form, mounted `readOnly` | PP-R20, PP-R76 (P2) | no frame (as F1) |
| F5 | `a-page-whose-runtime-does-not-start-shows-static` | new | same | runtime blocked (harness option, question 2); a page with `format: 2` | PP-R21, PP-R43 | no frame (as F1) |

T1 to T3 assert through the API only (status, JSON fields, the font bytes' digest and `ETag`); F1
to F5 through what a user sees (computed colour of a link and `.vam-accent`, the logo in the label
strip and in the page, "Made by an agent", the confirm and its 0.5 s arm, `inert` on the frame, the
message text in `[data-vam-message]`, the reload banner, "Update the app to view this page") and
console warnings. F3: a message posted from the main window and malformed ones from the frame
(Playwright `frame.evaluate`) are dropped with a warning; after 101 drops a valid `open` draws no
confirm. F4 also asserts the frame is still on the page after the submit (P2). Wrong reasons (any
fails W0 review): a failure in arrange, a test timeout, an unmocked call, a pass without the strict
switch; for T1 to T3 any class other than `product`.

Unit-test proven, no scenario: PP-R1 to R11, R12 to R15, R22, R30, R31, R32, R33, R34 to R40,
R48, R50 (desktop check), R51 to R57, R59 to R66, R72 to R75, R77 (P3). Each item names its tests.

**Must stay green:** the five current `E2E_SPECS` files, `src/jig/specDigest.test.ts`,
`src/config/tauriConfig.test.ts`, all of `yarn test`; VAM fast tier and the route sweep test.

**Items**

- [ ] **PP-1b.0** (W0, VAM; no requirement flips): T1 to T3 as `status: pending` with
  `expectFail { step: when.1, class: product }`; `guards` on the new theme files. Harness, in
  `vam-e2e` `identity-request`: `bodyFile: <world/fixtures path>` (raw bytes) with `contentType`,
  `padTo: <bytes>` (for the 2 MiB + 1 case, no large file in the repo), and
  `headers: { <name>: <matcher> }` and `bodySha256: <hex | {{remembered}}>` on the answer; `check`
  lints them; README lines. Teardown: a scenario that writes `/v1/node/theme` or
  `/v1/node/theme/fonts/*` gets the theme reset (bootstrap key) and its fonts deleted at teardown,
  404/405 ignored (route missing before W1). Fixtures: `world/fixtures/fonts/` with a tiny valid
  WOFF2 (`wOF2` magic) and a non-WOFF2 file. Check: each of T1 to T3 red at `when.1`, class
  `product`, via `scripts/e2e/run.sh --scenarios`.
- [ ] **PP-1b.0b** (W0, Squrell-App; no requirement flips): `e2e/page-frame.spec.ts` with F1 to F5,
  each starting with `pending()`, strict switch `PAGE_FRAME_STRICT=1`, 5 s action and expect
  timeouts, Desktop Web only, `afterEach` `expectNoUnmockedCalls`. `e2e/fixtures/pageFrameMock.ts`
  in the `myAssistantMock.ts` style: signed-in user; `GET /v1/node/theme` (the 4.6 shape);
  `GET /v1/node/theme/fonts/{name}` (WOFF2 bytes, `ETag`); the screens' existing calls; anything
  else 404 and recorded. Fixture `CleanPage` JSON per scenario (shapes from design section 3) handed
  to the harness route by `page.addInitScript` (question 2). Add the spec to `E2E_SPECS`.
- [ ] **PP-1b.1** (W1; PP-R23, R24, R25, R26, R31, R58, R59): `node_theme.rs`: table as design
  section 3 (`CHECK id = 1`, `updated_by`), init beside `node_notify` in `workflow.rs`; `Theme`
  struct (serde, `deny_unknown_fields`) with the closed token names, `logo`, `locked`, `locale`
  (default `en`), `currency` (default `EUR`); validation: names, `#RRGGBB`, contrast 4.5:1 for
  text/surface and brandText/brand (WCAG relative luminance), font tokens bundled (`fonts.json`) or
  uploaded, logo `data:` PNG/JPEG/WebP/GIF/AVIF/SVG at most 64 KiB (magic bytes), `locked` subset of
  `logo`/`brand`, body at most 96 KiB (route limit), locale and currency (question 7); one tone list
  (Jig's five plus `accent`, `muted`) with its token map (question 6). VAM default theme as a const;
  an unreadable row logs and answers the default. `api/node_theme.rs`: `GET /v1/node/theme`
  (`node:read`; `bundledFonts` from `fonts.json`, `fonts` from the table), `PUT` (`users:admin`,
  `Idempotency-Key`), 400 `InvalidContract`, 403. Audit record (actor, route, changed token names).
  `spec/page/fonts.json` (the bundled list: family, weight or range, style, file; question 8),
  `include_str!`'d. Tests: `node_theme::tests::{tables_created_on_start, default_when_unset,
  default_when_row_unreadable, put_needs_users_admin, refuses_each_rule, contrast_ratio,
  locale_and_currency_defaults_and_refusals, tones_are_the_seven, audit_names_changed_tokens}`.
- [ ] **PP-1b.2** (W1; PP-R27, R28, R29, R30, R31, R44 to R49): `node_theme_fonts` table;
  `GET /v1/node/theme/fonts` (list), `PUT /v1/node/theme/fonts/{name}?family=&weight=&style=`
  (`users:admin`, `Idempotency-Key` required, raw body, `DefaultBodyLimit` just over 2 MiB so the
  route answers 413 itself; slug, weight 100 to 900, style; `wOF2` magic; family not bundled; 409
  on a 25th name; replace by name), `GET .../{name}` (bytes, `ETag` = digest, 404),
  `DELETE .../{name}` (204, 404, 409 when a theme font token names its family). Idempotency:
  question 9. Audit with the digest. `docs/api/openapi.yaml` six paths; `sdk/typescript`
  `npm run gen`; docs page section in `orchestrator/api.md`. Tests:
  `node_theme::tests::{font_put_refuses_bad_magic_bundled_family_bad_slug_weight_style,
  font_put_over_2mib_is_413, twenty_fifth_font_is_409, font_put_needs_key_and_repeat_stores_once,
  font_get_etag_and_404, font_delete_204_404_and_409_when_used, font_audit_has_digest}`; T1 to T3
  green.
- [ ] **PP-1b.3** (W2; PP-R1, R2, R5, R8, R51, R52, R60 to R63, R9): new crate `crates/vam-page`
  (workspace member, `thiserror`, no I/O, no async, no `unwrap`): `FileSource`, `clean`,
  `CleanOptions { limits, allowed_fonts }`, `CleanPage`, `PageIssue` (kind, severity, file, line,
  col for CSS, message, fix), `INVALID_PAGE_PREFIX`. Byte caps before parsing, UTF-8 check, html5ever
  parse through a line-recording sink, element and attribute allowlists from design 4.1 as one
  table, depth and element caps, assets by magic bytes with per-type and total caps, re-serialise
  `body` only from the allowlisted tree (anything unknown is refused, never copied). Warnings
  (`MissingAlt`, `UnlabeledInput`, `UnknownFont`, `ChromiumOnly`, `HeadingOrder`). Tests per spec
  Proves names: `elements_and_attributes`, `issue_position`, `assets`, `caps`, `warnings`, `utf8`,
  `link_elements`, plus a hostile-input table (mixed case, entities, `javascript:` with
  whitespace and entities, SVG `use` to outside, `srcset`, `formaction`, namespaced attributes).
- [ ] **PP-1b.4** (W2; PP-R3, R4, R6, R7, R34 to R38, R53, R64, R65, R66): SVG rules (`href` only
  `#id`; `animate`/`set` not on `href` or `on*`); links (`#id` kept, `http(s):`/`mailto:` moved to
  `data-vam-href`, other schemes and relative pages `BadScheme`, meta refresh `Redirect`); CSS with
  lightningcss (`visitor`): `@import`/`@namespace`, `url()` and `@font-face src` to assets or small
  `data:image/*`, `--vam-*` set, `!important` in `style`, local `.css` links inlined in source order;
  `data-vam-*` from design 4.3 only, action names, `actions` list, `<img data-vam-logo>` without
  `src`. Tests: `svg`, `links`, `css`, `reserved`, `logo`.
- [ ] **PP-1b.5** (W2; PP-R10, R11): `orchestrator/src/page_clean.rs`: `FileSource` over the
  workspace head (`read_workspace_file_from_head` with the cap), `spawn_blocking` + 2 s timeout +
  `catch_unwind`, `page check failed, try again` and a log on panic or timeout, issues joined after
  `invalid page: `; no caller yet (lane 2). `deny.toml` exception per P5 (or per PP-R11 as written if
  P5 is dropped, which will fail `cargo deny`). Tests: `page_clean::tests::{clean_page_from_head,
  issues_start_with_prefix, panic_gives_try_again, timeout_gives_try_again}`; local
  `cargo deny --exclude-dev check licenses` pasted.
- [ ] **PP-1b.6** (W3, VAM PR; PP-R12 source, PP-R13, R14, R22, R39, R40, R54, R56, R72, PP-R76):
  `spec/page/runtime.js` (ES2020, no build, about 400 lines; reads only `data-vam-*`; accepts only
  `window.parent`; screens, go, toggle, sort, filter in memory; auto height with `size` clamped 40 to
  20 000; `#id` clicks handled (no native follow, 1a) and sent as `scroll` in auto mode; `data-vam-href`
  click sends `open`; `action` and `result` with restore and `[data-vam-message]` as text; `print`:
  `vam-print`, all screens, `details` open, `print()`; `slide {n}` on decks only; `init` with
  `restore`; `ready` once with its sha256 (question 3); `preventDefault` on every submit (P2)),
  `spec/page/base.css` (theme variables in `vam.base`, the locked rules for links, buttons,
  `.vam-accent`, logo), `spec/page/bridge.schema.json` (design 4.4, the four app-to-frame and five
  frame-to-app types with rates). `.gitattributes`: `spec/page/** text eol=lf` (1a: CRLF changed the
  hash).
- [ ] **PP-1b.7** (W3, Squrell-App PR; PP-R12 to R14, R22, R39, R40, R54, R56, R72, PP-R76):
  vendor `spec/page/` into `src/pageframe/spec/`; `src/pageframe/specDigest.ts` (+ test) pinning the
  digest as Jig does; `src/pageframe/runtime.test.ts` (jsdom, loads the vendored file): the spec
  Proves titles (screens, toggle, sort, filter; size clamp; restore; scroll; print; ready hash; go to
  slide; slide ignored outside decks) and "submit is prevented".
- [ ] **PP-1b.8** (W4; PP-R15, R16, R67, R68, R17, R41, R42, R21, R43, R22, R55, R57, R73, R74, R75):
  `src/pageframe/`: `SANDBOX` constant and `PageFrame` (`referrerpolicy="no-referrer"`, title);
  `buildFrameDocument(page, theme, fonts, opts)` in the PP-R16 order (frame CSP meta with the runtime
  hash, `@font-face` as `data:` only for `page.fonts`, `@layer vam.locked, vam.base;`, theme
  variables and `base.css`, locked items `!important`, page CSS, body, runtime; tile mode leaves the
  runtime out); load as `blob:` (P1) and revoke on rebuild; theme from `GET /v1/node/theme`
  (`src/services/pageTheme.ts`, web `apiGet`, desktop `vamd_get`), brand fonts by GET (desktop: new
  `vamd_get_bytes` command returning base64, registered in `generate_handler!`); logo filled from the
  theme and drawn in the label strip with the agent name and "Made by an agent"; states
  `Building/Loading/Ready/Static/Refused` (3 s `ready` timer, reload banner; `format > 1` refused
  with "Update the app to view this page"); rebuild with `restore` on theme change or reload; tile
  mode (no runtime, fixed size, no `ready`, no Static, rebuild with no message); deleted brand font
  falls back silently. Harness route (question 2). Tests:
  `src/pageframe/sandbox.test.ts::sandbox flags`, `frameDocument.test.ts::order, fonts only those named,
  data URLs, locked layer`, `PageFrame.test.tsx::{tile mode (four cases), font fallback, static after 3 s,
  refused when format is newer, rebuild with restore}`. Turns F1 and F5 green.
- [ ] **PP-1b.9** (W4; PP-R32): 12 OFL WOFF2 Latin files in `public/fonts/` with their OFL texts,
  matching `fonts.json`; app `@font-face` for Hanken Grotesk; the Google Fonts link and preconnects
  removed from `index.html`. Tests: `src/pageframe/bundledFonts.test.ts::{public/fonts holds the 12
  files fonts.json lists, index.html has no Google Fonts link}`.
- [ ] **PP-1b.10** (W5; PP-R18, R19, R20, R69, R70, R71): `src/pageframe/bridge.ts` validator
  (source is the frame's `contentWindow`, origin `"null"`, envelope `{vam: "bridge", v: 1}`, type,
  fields and rates from `bridge.schema.json`; drop with a console warning and a counter; `Stopped`
  after 100 drops, listener removed); link-out confirm drawn by the app outside the frame (http,
  https, mailto, at most 2 048 chars; frame `inert` while it shows; buttons armed after 0.5 s; opens
  only on confirm: web `window.open(url, "_blank", "noopener,noreferrer")`, desktop the opener
  plugin); `action` with `readOnly` or no `onAction` answered with
  `result {clickId, ok: false, message: "Actions are not available here"}`. Tests:
  `bridge.test.ts::{wrong source, wrong origin, bad envelope, unknown type, bad fields, over rate,
  stops after 100}`, `LinkConfirm.test.tsx::{inert, arms after 0.5 s, opens only on confirm}`,
  `PageFrame.test.tsx::read-only action refused`. Turns F2, F3, F4 green.
- [ ] **PP-1b.11** (W6; PP-R33): `nginx.conf` enforced `Content-Security-Policy` (design 4.5 web
  policy with `'sha256-<runtime>'`), report-only removed, in every app location; the "nginx CSP
  header" step flipped (enforcing header with the hash, no report-only). `src/pageframe/cspHash.test.ts`:
  the hash in `nginx.conf` and `tauri.conf.json` equals the sha256 of the vendored `runtime.js`.
  Question 4 (no report-only release).
- [ ] **PP-1b.12** (W6; PP-R50, P4): `tauri.conf.json` `security.csp` (web policy plus
  `ipc: http://ipc.localhost` in `connect-src`) and `devCsp` for Vite (HMR socket, inline preamble);
  `tauriConfig.test.ts` cases for both. `desktop-check.yml` and the `desktop-check` feature as in the
  section above; the 1a spike harness, `frame-spike` feature, `frame-spike.conf.json` and the two
  `*.spike.ts` specs deleted (1a question 5). Results table (Windows, Linux, macOS × boot, sign-in,
  thread, connector page, page frame `ready`, violations) in the PR body.
- [ ] **PP-1b.13** (W6; PP-R40 desktop, PP-R77 / P3): Tauri command `print_page(html)` used by
  `PageFrame.print()` only on macOS desktop (elsewhere it posts `print`): the app builds a print form
  of the frame document (no runtime script, all screens shown, `details` open, CSP meta with
  `script-src 'none'`), opens a hidden window labelled `page-print` (in no capability), denies every
  navigation after the first load, calls `print()` and closes it. Tests:
  `printDocument.test.ts::no script, CSP meta, screens shown, details open`;
  `cargo test print_page` (window label, navigation denied) run locally and pasted; the owner's Mac
  check.

**Waves**

VAM PRs run the fast tier plus their `CI:` scenarios (free, public repo); every wave is `lane: no`
(no VM path). Squrell-App has no CI-tier parser: its `CI:` line names what the wave turns green;
`pr-tests.yml` always runs tsc, vitest and the mocked `E2E_SPECS`. Push once when ready, fixes
batched in one push, at most one re-run for an infrastructure failure. A W3 pair is one agent and
two PRs: the VAM PR merges first, then the Squrell-App PR pins the merged digest.

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Local check (once before the push) | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PP-1b.0, 1b.0b | none (T1 to T3, F1 to F5 red, right reason) | none | VAM and Squrell-App (2 PRs) | Sonnet 5.5 low (scenarios, a mock and two small harness fields in an existing style) | ~200K tokens, 90 min | approval | VAM: `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --scenarios <T1,T2,T3>` (each red at `when.1`, `product`); `scripts/ci/local.sh --fast --base origin/feat/page-protocol`. App: `yarn tsc --noEmit`; `PAGE_FRAME_STRICT=1 npx playwright test --project='Desktop Web' e2e/page-frame.spec.ts` (all five fail at the step in the table); non-strict over `E2E_SPECS` (all pass) | VAM `CI: scenarios=an-org-admin-sets-the-theme-and-every-member-reads-it,a-theme-that-breaks-the-rules-is-refused,an-org-admin-uploads-a-brand-font-and-members-fetch-it` (pending); App `CI: e2e=a-page-shows-in-the-locked-frame-with-the-org-theme,a-link-in-a-page-opens-only-after-the-app-confirms,a-bad-bridge-message-is-dropped-and-a-flood-stops-the-frame,an-action-in-a-read-only-page-is-refused-by-the-app,a-page-whose-runtime-does-not-start-shows-static (all pending)` | [ ] | |
| 1 | PP-1b.1, 1b.2 | T1, T2, T3 | PP-R23 to R31, R44 to R49, R58, R59 | VAM | Sonnet 5.5 medium (two tables, six routes, a binary route with its own body limit, idempotency and audit, OpenAPI and SDK regen) | ~350K tokens, 150 min | 0 | `scripts/ci/local.sh --fast --base origin/feat/page-protocol --scenarios <T1,T2,T3>`; `cd sdk/typescript && npm run check:gen` | `CI: scenarios=an-org-admin-sets-the-theme-and-every-member-reads-it,a-theme-that-breaks-the-rules-is-refused,an-org-admin-uploads-a-brand-font-and-members-fetch-it` | [ ] | |
| 2 | PP-1b.3, 1b.4, 1b.5 | unit: vam-page, page_clean | PP-R1 to R11, R34 to R38, R51 to R53, R60 to R66 | VAM | Opus 5.5 high (the HTML and CSS allowlist is the security boundary for model-written content; brief asked for it, outside playbook §2: question 11) | ~600K tokens, 240 min | 0 (independent of 1) | `scripts/ci/local.sh --fast --base origin/feat/page-protocol` (new crate forces the workspace); `cargo deny --exclude-dev check licenses` (pinned tool from `scripts/release/install-tool.sh`), pasted | `CI: tests=workspace` (PP-R11's CI proof is the release PR's `cargo deny`) | [ ] | |
| 3 | PP-1b.6, 1b.7 | unit: spec digest, runtime (jsdom) | PP-R12, R13, R14, R22 (runtime side), R39, R40 (runtime side), R54, R56, R72, PP-R76 (P2) | VAM, then Squrell-App (2 PRs) | Sonnet 5.5 medium (both repos; plain JS with no build step against a fixed bridge table) | ~300K tokens, 150 min | 0 | VAM: `scripts/ci/local.sh --fast --base origin/feat/page-protocol`. App: `yarn tsc --noEmit`; `yarn test` | VAM: none beyond the fast tier. App `CI: unit=src/pageframe/specDigest.test.ts,src/pageframe/runtime.test.ts` | [ ] | |
| 4 | PP-1b.8, 1b.9 | F1, F5 | PP-R15, R16, R17, R21, R22, R32, R41, R42, R43, R55, R57, R67, R68 (P1), R73, R74, R75 | Squrell-App | Sonnet 5.5 medium (document builder, theme and font loading on web and desktop with one new Tauri command, frame state machine, tile mode) | ~400K tokens, 180 min | 1 (theme shape), 3 (runtime) | `yarn tsc --noEmit`; `yarn test`; `cargo test --manifest-path src-tauri/Cargo.toml vamd_get_bytes`; `PAGE_FRAME_STRICT=1 npx playwright test --project='Desktop Web' e2e/page-frame.spec.ts -g "locked-frame\|does-not-start"`; non-strict `E2E_SPECS` | `CI: e2e=a-page-shows-in-the-locked-frame-with-the-org-theme,a-page-whose-runtime-does-not-start-shows-static unit=src/pageframe/sandbox.test.ts,src/pageframe/frameDocument.test.ts,src/pageframe/PageFrame.test.tsx,src/pageframe/bundledFonts.test.ts` | [ ] | |
| 5 | PP-1b.10 | F2, F3, F4 | PP-R18, R19, R20, R69, R70, R71 | Squrell-App | Sonnet 5.5 medium (bridge validator and confirm; the orchestrator reads the validator in review: question 11) | ~250K tokens, 120 min | 4 | `yarn tsc --noEmit`; `yarn test`; strict `-g "link-in-a-page\|bad-bridge\|read-only"`; then all five strict; non-strict `E2E_SPECS` | `CI: e2e=a-link-in-a-page-opens-only-after-the-app-confirms,a-bad-bridge-message-is-dropped-and-a-flood-stops-the-frame,an-action-in-a-read-only-page-is-refused-by-the-app unit=src/pageframe/bridge.test.ts,src/pageframe/LinkConfirm.test.tsx` | [ ] | |
| 6 | PP-1b.11, 1b.12, 1b.13 | nginx step (enforced), config and hash tests, desktop results table | PP-R33, R40 (macOS), R50 (P4), PP-R77 (P3) | Squrell-App | Opus 5.5 high (CSP enforcement on web and desktop and a new window that loads model-written HTML; brief asked for it: question 11) | ~350K tokens, 180 min plus the owner's Mac | 4 (fonts, harness), 5 | `yarn tsc --noEmit`; `yarn test`; the nginx step's script under Docker if available; `cargo test --manifest-path src-tauri/Cargo.toml --features desktop-check print_page`, pasted | `CI: unit=src/pageframe/cspHash.test.ts,src/config/tauriConfig.test.ts,src/pageframe/printDocument.test.ts step=nginx CSP header desktop=desktop-check.yml dispatch (windows, ubuntu; macos on the owner's Mac)` | [ ] | |

**Order and cost.** W0 → W1 → W2 → W3 → W4 → W5 → W6, one at a time (W2 may swap with W1; W4 needs
W1's shape and W3's runtime). Nine PRs: four VAM (free Actions), five Squrell-App (five billed PR
runs of about 25 Linux minutes). One desktop dispatch in W6 (Windows and Linux, about 45 billed
minutes), a second only after one batched fix. No paid macOS runner unless the owner says so.

**Owner's part (W6).** About 30 minutes on his Mac through Remote Control: `yarn desktop:check`,
sign in to his node, open a thread, a connector page and the harness page, press Print and confirm
the dialog shows the page; note any CSP break.

**Open questions** (each with a default)

1. **Nine named scenarios, cap is eight.** Default: P6, fold PP-R49 into T3 (its last steps: set the
   theme's heading font to the uploaded family, DELETE is 409, reset, DELETE is 204). If refused,
   keep nine.
2. **Mount point for the Playwright titles and the desktop check** (no page surface before lane 2).
   Default: a harness route `#/dev/page-frame`, registered only when `import.meta.env.DEV` or the
   build flag `VITE_PAGEFRAME_HARNESS=1` (set by `desktop-check` only, never by `release.yml` or the
   deploy); it reads a `CleanPage` and options (`readOnly`, `tile`, agent name, a wrong runtime hash
   for F5) from `window.__VAM_PAGE_FIXTURE__`, and the theme and fonts from the (mocked) routes. A
   unit test fails if the route is reachable without the flag in a production build.
3. **PP-R54: how the runtime knows its own sha256** (a file cannot hold its own hash). Default: it
   hashes `document.currentScript.textContent` with `crypto.subtle.digest` before sending `ready`;
   fallback, if `crypto.subtle` is missing in a webview: the app writes the hash into a
   `<meta name="vam-runtime">` in the frame head and the runtime echoes it.
4. **PP-R33 vs design 4.5 "report-only for one release, then enforced".** 1a's report-only never
   reached `main` (it ships with this lane), so no field release ran report-only. Default: follow the
   approved spec and enforce in 1b (the 1a violation list is only Google Fonts, removed in W4).
   Alternative: release 1a's report-only to `main` first and enforce one release later.
5. **PP-R11 crate list.** Default: P5 (seven crates of the lightningcss family). As written it fails.
6. **PP-R59 "tones" in a theme** (the theme JSON has no tone field). Default: one tone list in the
   theme module (`neutral info success warning danger accent muted`) with a fixed map to tokens
   (`accent` → `brand`, `muted` → `muted`, `neutral` → `text`, the rest by name), a lookup that
   refuses any other name, unit-tested; no new theme field. 1c's Blocks checker uses it.
7. **PP-R58 valid locale and currency.** Default: locale a BCP 47 language tag
   (`^[a-z]{2,3}(-[A-Z][a-z]{3})?(-([A-Z]{2}|[0-9]{3}))?$`), currency `^[A-Z]{3}$`; no full ISO list.
8. **Which 12 bundled fonts.** Default (all OFL, Latin subset): Hanken Grotesk, Inter, Source Serif 4,
   Lora (each variable, roman and italic: 8 files), IBM Plex Sans 400 and 600, IBM Plex Mono 400 and
   600 (4 files).
9. **PP-R48 font idempotency.** No shared replay store exists. Default: PUT replaces by name, so a
   repeat never makes a second row; a repeat with the same key and the same digest answers the stored
   record and writes no second audit row. No new column.
10. **P4 signed-in views on Windows and Linux.** Default: stub vamd in the dispatch (section above).
    Fallback if the stub costs too much: Windows signed-in views on the team checklist at release,
    Linux boot only (not shipped), recorded as a class A note as in 1a.
11. **Models.** Opus 5.5 high for W2 and W6 is outside playbook §2 (Opus is the breakdown agent
    only; the security boundary row says Sonnet high). Default: as briefed, Opus high for W2 and W6;
    W5 (the bridge validator, also a boundary) on Sonnet 5.5 medium with the orchestrator reading
    `bridge.ts` in review. The owner confirms before W2 starts (playbook §1).
12. **How the app learns of a theme change** (PP-R22, R75; no push). Default: the theme query
    refetches on window focus and after any theme write the app makes; the requirement is proven by
    the unit tests that give `PageFrame` a new theme.
13. **Where the app sends `print` from** (PP-R40, P3). Default: `PageFrame.print()` only; no Print
    button in 1b (lane 2's page view adds one); the harness page has one for the checks.

**Ambiguous or not buildable as written** (for the coordinator)

- PP-R11: not buildable as worded (P5).
- PP-R54: self-hash method unstated (question 3).
- PP-R59: no tone field in the theme (question 6).
- PP-R33: conflicts with design 4.5's report-only release (question 4).
- PP-R57, R73 to R75 say "in chat or on the dashboard", but no card is a page until lane 2; proven on
  `PageFrame` alone. PP-R10 "store nothing": nothing stores until lane 2; proven by the function's
  result.
- PP-R63: buildable, but needs a custom html5ever sink for HTML lines (code map).

**Phase close:** all waves merged into the lane; the eight scenarios `active` and green; spec PP-R
lines set to `met` with PR links and the P1 to P6 rows in the spec changes table; desktop results
table in the W6 PR; team checklist (theme PUT and GET with curl, font upload, the web app loads with
no CSP errors in the console, the desktop app signs in on Windows); release on the owner's word.

### Phase 1c — Blocks compiler

**1c CLOSED 2026-12-08.** VAM #356 (grammar trial, 40/40 first try, blocks/1 locked), #358 (checker), #360 (renderer); Squrell-App #82 (three frame scenarios on golden pages). Spec `3-blocks-compiler.md` verified. No route yet: lane 2 calls `check` from `page_publish` and `render` from the page-version GET. Known: one cold-run failure of the F2 link scenario seen locally (1 in 8 runs), never in CI.

**Goal:** vamd can check a short Blocks program (`blocks/1`) against the 29-component catalog,
`page.json` and the snapshot shape, returning errors made for one repair round, and render a checked
program with a snapshot into a clean Page from host templates; a grammar trial gates the lock.  
**Depends on:** 1b (`vam_page::clean`, `CleanPage`, the frame and harness route, `base.css`, theme
`locale`/`currency`, the tone list). VAM lane `feat/page-protocol` at `d3c29cf`; Squrell-App lane
`feat/page-protocol` at `2340622`.  
**Spec:** `spec/features/page-protocol/3-blocks-compiler.md` (approved 2026-12-08 09:50Z, coordinator
for Roshan; 81 live BK-R ids, 14 withdrawn).  
**Plan:** not approved (breakdown below).  
**Exit:** every wave merged with its CI green; the frame scenarios below `active` and strict-green in
`E2E_SPECS`; every BK-R `Status: met` (unit-proven ones with the named tests, BK-R29/R30 with the
results fixture and the owner's lock note); no route added (lane 2 wires `page_publish` and the
page-version GET).

**Code map** (VAM `d3c29cf`, Squrell-App `2340622`)

- `crates/vam-page/src/lib.rs:157` `clean(entry, &dyn FileSource, &CleanOptions) -> Result<CleanPage,
  Vec<PageIssue>>`; `CleanPage` at `:135` (format, title, lang, css, body, assets, fonts, actions,
  warnings). The cleaner already allows `popover`/`popovertarget` (`rules.rs:16-18`), inline SVG
  (`rules.rs:396`), `@container` (`css.rs:575`) and rewrites `http(s):`/`mailto:` anchors to
  `data-vam-href`. Html blocks are fragments, so the compiler wraps one in a document and serves it
  through an in-memory `FileSource`.
- `vam-page` does not depend on `vam-spec`; `vam-spec` is a dependency of 16 crates, the musl guest
  `vam-runtime` among them. A plain `vam-spec → vam-page` edge pulls html5ever and lightningcss into
  all of them: put `blocks` behind a `vam-spec` cargo feature `blocks` (optional `vam-page` dep),
  enabled by `vam-orchestrator` and by vam-spec's own tests (question 6).
- Tones: `crates/vam-orchestrator/src/node_theme.rs:35` `TONES`, `:86` `tone_token`; locale and
  currency on the `Theme` struct (`:164-175`, defaults `en`/`EUR`, validators `:221`, `:249`).
  `vam-spec` cannot see this crate: the tone list moves to `vam-spec` (one list, PP-R59 and research
  question 3) and `node_theme` re-exports it; `render` takes a small `blocks::Theme` (gap G2).
- Jig: `crates/vam-spec/src/jig.rs:87` `JigError` (path style), `:361` `catalog_digest` hashes every
  file of `spec/jig/` only, so a catalog in `spec/page/blocks/` leaves the Jig digest and the app's
  `src/jig/specDigest.test.ts` unchanged (BK-R24).
- Runtime 4.3 reads `data-vam-action` on `form` and `button` (`spec/page/runtime.js:246`, `:351`,
  `:378`), the `[data-vam-message]` slot (`:238`), `data-vam-sort` and `data-vam-filter`.
- Research (project files `rust-ui/research/blocks/`): `proto/blocks_check.py` (stdlib Python
  checker, one catalog table, 19 test programs in `proto/tests/`), `reference.md` (model prompt),
  `trial/` (20 tasks with schema and `page.json`), `trial-out/{sonnet,haiku}/`. **A first trial ran
  on 8 Dec** (`trial-results.md`): Sonnet 15/20 then 20/20, Haiku 19/20 then 20/20, both 34/40 = 85%
  first try (exactly the bar) and 100% after one round; every Sonnet failure was chart fields written
  as field-name strings. It recorded no per-task HTML token counts and no screenshots (gap G4).
- Squrell-App: `e2e/page-frame.spec.ts` (F1 to F5, `pending()` with `PAGE_FRAME_STRICT=1`),
  `e2e/fixtures/pageFrameMock.ts` (`installPageFixture`, `cleanPage`, `defaultTheme`, harness route
  `/#/dev/page-frame`; fixture options `readOnly`, `tile`; no frame width option and no recorder for
  an accepted `action`). Squrell-App is private: each PR run is billed.

**Scenario delta**

| # | Scenario | Change | Layer | Given | Proves | Red for the right reason (W0) |
|---|---|---|---|---|---|---|
| B1 | `a-blocks-card-shows-in-the-locked-frame-with-the-org-theme` | new (spec-named) | Squrell-App `e2e/page-frame.spec.ts`, Desktop Web, vamd mocked | `defaultTheme()` with a known `success` colour; fixture `e2e/fixtures/blocks/card-chart.page.json` made by VAM `render` from a trial card (Heading, two Stats, a Badge with a tone map, a BarChart of 4 points, one null path) | BK-R20 (as named); by use BK-R15, R18, R32, R45, R67 | W0 placeholder fixture (title only): fails at "the chart `svg` in the frame has 4 bars" |
| B2 | `a-blocks-page-stacks-in-a-narrow-frame` | new (proposed, gap G9) | same | fixture `app-narrow.page.json` (a Row of 3 Texts, a Grid of 4 Stats, a 6-column Table) mounted 400 px wide | BK-R70 | placeholder: fails at "Row children stack" |
| B3 | `a-blocks-button-confirms-then-sends-its-action-from-the-frame` | new (proposed, gap G9) | same | fixture `app-actions.page.json` (Tabs with 2 tabs; a Button with `confirm:` and `values: {id: data.id}`), not read-only, harness records accepted actions | BK-R22, R59, R71 | placeholder: fails at "second tab's panel shows after its label is clicked" |

B1 to B3 assert what a user sees: the frame with the page title, the chart's `rect` count, the Badge's
computed colour equal to the theme's `success`, `—` for the null value, no `script` element in the
frame document; B2 bounding boxes (Row children on separate lines, Grid two columns wide, the table
wrapper's `scrollWidth > clientWidth` with `overflow-x: auto`); B3 the tab panel switch with no
script, the popover opening on the first click, nothing sent until the popover's submit, then one
bridge `action {name, values: {id}}` recorded by the harness. Wrong reasons (any fails W0 review): a
failure in arrange, a timeout, an unmocked call, a pass without the strict switch, a missing fixture
file. Only B1 is named by the spec; B2 and B3 come from gap G9 (class A, Proves lines). If G9 is
dropped, delete B2, B3 and the lines that cite them; the phase then has one scenario (question 1).

Unit-test proven, no scenario: every other BK-R (spec Proves lines); BK-R29/R30 by the results
fixture; BK-R24 by the existing Jig tests. Each item names its tests.

**Must stay green:** VAM fast tier (vam-spec forces the workspace), `vam-spec` `jig` tests and
`catalog_digest`; Squrell-App F1 to F5, `src/jig/specDigest.test.ts`, `src/pageframe/*.test.ts`, all
of `yarn test`.

**Items**

- [x] **PP-1c.0** (W0, Squrell-App, draft PR; no requirement flips): B1 to B3 in
  `e2e/page-frame.spec.ts`, each starting with `pending()`, Desktop Web only, `afterEach`
  `expectNoUnmockedCalls`; placeholder fixtures `e2e/fixtures/blocks/{card-chart,app-narrow,
  app-actions}.page.json` (valid `CleanPage`, title only); fixture fields `width` and
  `recordActions` declared in `PageFixture` (the harness reads them in W4). Check: strict run fails
  each at the step in the table, non-strict `E2E_SPECS` passes; output pasted in the PR body. The PR
  stays a draft (drafts run nothing) and carries W4 (question 2).
- [x] **PP-1c.1** (W1, VAM; BK-R29, BK-R30): the grammar trial and the lock. Copy the 20 tasks
  (schema, `page.json`, `snapshot.json`) into `spec/page/blocks/trial/` (they become BK-R27's fixed
  corpus). Apply the trial's reference fixes (chart field accepts a field-name string, one chart
  example, Select `{value, label}`, `percent` fraction, Stat tone, interpolation in titles; question
  3) to `reference.md` and `proto/blocks_check.py` (proto tests still pass), then run the 20 tasks
  with Sonnet and Haiku (blind, `reference.md` only, one repair round with the checker's output),
  and Sonnet once more for the HTML version of each task. Write `spec/page/blocks/grammar-trial.md`:
  per task and model first-try pass, pass after one round, Blocks and HTML tokens (o200k,
  `tokens/measure.py`), a screenshot column filled in W3 (gap G4), totals against the bar, and the
  8 Dec run as history. Lock note: the owner reads it and writes "lock blocks/1" in the PR before
  merge; if the bar fails, change names and argument style and rerun (BK-R30) before W2.
- [x] **PP-1c.2** (W2, VAM; BK-R31, R26, R3, R75, R33, R34, R7, R76, R35, R36, R37, R39, R5, R40,
  R44, R49, R83, R63, R64, R81, R84, R86, R68, R69): `crates/vam-spec/src/blocks/` (mod, `lex.rs`,
  `parse.rs`, `model.rs`, `issue.rs`) behind feature `blocks`. Byte caps before parsing (64 / 16
  KiB by kind), lexer (double quotes, `"""` strings, escapes, names `[a-z][a-z0-9_]{0,39}`, commas
  required, `;`/`'`/`$`/`@`/`[0]` hints, first syntax error stops), `name = Expr` statements and `#`
  comments, values (literals, lists, maps, calls, refs, `data.`/`item.` paths, six format calls,
  `"{...}"` with `{{`/`}}`), operators only inside `when:`, `root`/`Page`, duplicate names, unknown
  refs, cycles, depth 16, statement counts, string length. `Issue {severity, code, path, line, col,
  message, fix}` as JSON (serde) and the one-line text form; at most 20, errors before warnings, by
  line, rest counted. `check(program, manifest, snapshot, opts) -> Result<Checked, Failed { issues, omitted }>`,
  `opts.kind` card or app. Tests per spec Proves: `parse`, `root`, `duplicate_names`, `cycles`,
  `unknown_refs`, `lexer`, `arguments`, `values`, `no_state`, `operators`, `interpolation`,
  `no_indexing`, `app_caps`, `card_caps`, `item_caps` (string), `issue_format`, `issue_cap`, `pure`
  (no `std::fs`/`std::net`/`std::process` in the module, grep test, and no clock read). The 19 proto
  test programs are ported as fixtures with their expected codes.
- [x] **PP-1c.3** (W2, VAM; BK-R11, R37, R38, R42, R46, R47, R48, R79, R50, R51, R52, R80, R53, R54,
  R55, R56, R57, R58, R19, R72, R82, R85, R65, R87, R88, R89, R90, R91, R92, R73, R74, R24):
  `spec/page/blocks/catalog.json` (29 components, positional slots in order, named props with type,
  default and range, placement rules, tokens, aliases `Card`→`Section`, `Metric`→`Stat`), generated
  once from the proto table and `include_str!`'d; `blocks/check.rs`: unknown component (nearest
  name), positional only for required props in order, unknown or wrong-typed props refused, colour
  props refused with the token fix, tokens with nearest token (tone list moved from `node_theme` to
  `vam-spec`, re-exported), placement, `item` scope and nested rows, `when:` types, schema paths from
  `page.json` `schema` or inferred from `snapshot.json` (`bad_path` with nearest and field list,
  lists as values `wrong_type`), app page with neither refused, card with neither `unchecked`,
  card without `page.json` (format from `.blocks`; Form/Button refused), `format: "blocks/1"`,
  actions against `actions` and `effects` (names, fields, duplicates, required with the exact fix,
  types and enums), `Image` workspace path only, `Link` schemes, painted-component counts with refs
  expanded, list/column/row-action/field/tab/series/action caps. `blocks::catalog_digest()` (SHA-256
  of `catalog.json`) returned with `Checked`; `spec/page/blocks/catalog.blocks-1.json` frozen at the
  lock and a test that every component, prop, slot, default and token in it is still in
  `catalog.json` with the same order. Tests per spec Proves (`components`, `props`, `placement`,
  `when_types`, `tokens`, `colour_props`, `item_scope`, `nested_rows`, `schema_paths`,
  `inferred_schema`, `schema_required`, `card_manifest`, `format_id`, `action_names`,
  `action_fields`, `missing_field`, `field_types`, `image`, `link`, `item_caps`, `catalog_digest`,
  `catalog_additive`); Jig tests and `catalog_digest` unchanged.
- [x] **PP-1c.4** (W2, VAM; BK-R17, R60, R62): `Html` at check: wrap the fragment in a document,
  `vam_page::clean` through an in-memory `FileSource` (workspace files for its images come from the
  caller's source), cleaner issues re-pathed under the block (`/stmt/html`, code `html_invalid` plus
  the cleaner's kind), any `data-vam-action` (or other `data-vam-*` runtime hook) refused, `Html`
  totals over 8 / 32 KiB refused `too_many`. Feature `blocks` adds the optional `vam-page` dep;
  `vam-orchestrator` enables it (`cargo tree -e features` pasted to show `vam-runtime` does not pull
  `vam-page`). Tests: `html_block`, `html_static` (check side), `html_cap`.
- [x] **PP-1c.5** (W3, VAM; BK-R32, R26, R15, R70, R71, R41, R45, R16, R77, R78, R67, R66):
  `blocks/render.rs`: `render(checked, snapshot, theme, files) -> Result<CleanPage, Vec<Issue>>`
  (gap G1, G2). HTML only from host templates in `spec/page/blocks/templates/` (one small template
  per component, `include_str!`, filled by an escaping writer, no template engine) and host CSS
  `spec/page/blocks/blocks.css` emitted as the page CSS (gap G3): `vam-b-*` classes using only
  `--vam-*` variables and `base.css` classes, tone classes from the tone list, container queries
  under 520 px (Row stacks, Grid one column or two for all-Stat grids, Table wrapper scrolls),
  Tabs as `:checked` radios. `when:` false leaves the component out; tone maps pick by rendered
  value with `_`; all text escaped (literals, interpolation, `{{`/`}}`); null or missing shows `—`,
  missing list shows `empty`; Table/List paint `limit` rows then "and N more"; Table `sort`/`search`
  map to the runtime's `data-vam-sort`/`data-vam-filter`. Tests: `render`, `template_allowlist`
  (every tag and class in output comes from the templates), `host_css` (snapshot), `tabs`, `when`,
  `tone_maps`, `escaping`, `interpolation`, `nulls`, `row_limit`, `pure` (render side).
- [x] **PP-1c.6** (W3, VAM; BK-R43, R20, R93): `blocks/format.rs`: `money number percent date
  datetime ago` with theme `locale` and `currency` (defaults `en`/`EUR`), `money(v, "USD")`,
  `percent` reads a fraction, a fixed separator and month-name table (question 4), `ago` from
  `theme.now`, datetimes in UTC (gap G1). `blocks/svg.rs`: BarChart (stacked, horizontal),
  LineChart (area), PieChart (donut) as inline SVG with `--vam-*` fills, axis labels thinned, at most
  6 series, the first 200 points then a "200 of N points" note, no script, no `href` but `#id`.
  Tests: `formats`, `chart_points`, chart SVG cases (each passes `vam_page::clean`).
- [x] **PP-1c.7** (W3, VAM; BK-R22, R59, R60, R61, R94, R95, R18, R27): Form and Button markup
  (`<form data-vam-action>`, field names on inputs, hidden inputs for `values`, submit, the
  `[data-vam-message]` slot, one form per row in Table actions); `confirm:` as a `popover` div with
  a `popovertarget` opener and the real submit inside, no runtime attribute; `Html` inserted with no
  interpolation, its CSS scoped by one wrapper class (CSS nesting under `.vam-b-html-N`, via
  lightningcss; question 5); `Image` listed in `assets` (read through `files`), `Link` written as
  an anchor the cleaner moves to `data-vam-href`; `vam_page::clean` on the output, its `CleanPage`
  returned. Tests: `action_markup`, `confirm_popover`, `html_static` (render side),
  `html_scoped_css`, `image_assets`, `link_markup`, `output_cleaned`, `output_passes_cleaner` over
  the 20 trial programs and 500 programs from a seeded generator in test code (no new dependency),
  failing on any cleaner error. Golden files `spec/page/blocks/fixtures/{card-chart,app-narrow,
  app-actions}.page.json` written by a test (`UPDATE_GOLDEN=1` rewrites, otherwise compares) for
  B1 to B3; screenshots of the 20 trial programs (through the 1b harness, local) added to
  `grammar-trial.md` (gap G4).
  W3 landed in VAM PR 360. Differences from the plan: templates, `blocks.css` and the golden files are
  at `spec/page/blocks/{templates,blocks.css,golden/}` (golden holds the `.blocks` source, snapshot,
  manifest and the `.page.json` for each scenario, not `fixtures/`); `UPDATE_GOLDEN=1 cargo test -p
  vam-spec golden` rewrites them; screenshots of the 20 trial answers are in `trial-shots/`.
  W4 copies only `golden/*.page.json`. BK-R20, R22, R59, R70, R71 stay pending until the scenarios run.
- [x] **PP-1c.8** (W4, Squrell-App, same PR as W0; turns B1 to B3 green; BK-R20, R70, R22, R59, R71
  scenario side, BK-R24 app side): copy the three golden files over the placeholders; the harness
  reads `width` (frame container width) and `recordActions` (accept an `action`, store it on
  `window.__VAM_PAGE_ACTIONS__`, answer `result {ok: true}`), dev harness only; remove the three
  `pending()` lines. `src/jig/specDigest.test.ts` unchanged and green.

**Waves**

Four PRs: three VAM (free Actions), one Squrell-App (one billed run at W4). VAM waves are `lane: no`.
One wave at a time.

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Local check (once before the push) | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PP-1c.0 | none (B1 to B3 red, right reason) | none | Squrell-App (draft PR, stays open for W4) | Sonnet 5.5 low (three tests and placeholders in the 1b style) | ~100K tokens, 45 min | approval | `yarn tsc --noEmit`; `PAGE_FRAME_STRICT=1 npx playwright test --project='Desktop Web' e2e/page-frame.spec.ts -g blocks` (three fail at the step in the table); non-strict `E2E_SPECS` | none (draft) | [ ] | |
| 1 | PP-1c.1 | results fixture; owner's lock | BK-R29, R30 | VAM | Sonnet 5.5 low (runs the trial as briefed: 60 short generations through Sonnet and Haiku subagents, Python checker, a results table) | ~250K tokens incl. the trial, 90 min | approval | `python3 -I proto/run_tests.py` (research copy); fixture totals checked by hand | docs-only if `plan.sh` treats `spec/` as docs, else fast tier, no `CI:` line | [ ] | |
| 2 | PP-1c.2, 1c.3, 1c.4 | unit: vam-spec blocks (check) | BK-R3, R5, R7, R11, R17, R19, R24, R26, R31, R33 to R40, R42, R44, R46 to R58, R60, R62 to R65, R68, R69, R72 to R76, R79 to R92 | VAM | Sonnet 5.5 medium (new module of about 2k lines, a cargo feature across two crates, the tone list moved out of the orchestrator) | ~500K tokens, 240 min | 1 (lock) | `scripts/ci/local.sh --fast --base origin/feat/page-protocol` | `CI: tests=workspace` | [x] | 358 |
| 3 | PP-1c.5, 1c.6, 1c.7 | unit: vam-spec blocks (render); golden fixtures | BK-R15, R16, R18, R20, R22, R26, R27, R32, R41, R43, R45, R59, R60, R61, R66, R67, R70, R71, R77, R78, R93, R94, R95 | VAM | Sonnet 5.5 medium (29 templates, SVG charts, locale formats; `vam_page::clean` stays the boundary on the output, so no high) | ~450K tokens, 210 min | 2 | `scripts/ci/local.sh --fast --base origin/feat/page-protocol` | `CI: tests=workspace` | [x] | 360 |
| 4 | PP-1c.8 | B1, B2, B3 | BK-R20, R22, R59, R70, R71 (scenario side), R24 (app side) | Squrell-App (the W0 PR, marked ready) | Sonnet 5.5 low (copy three files, two harness options, remove `pending()`) | ~120K tokens, 60 min | 3 | `yarn tsc --noEmit`; `yarn test`; strict `-g blocks`, then the whole file strict; non-strict `E2E_SPECS` | `CI: e2e=a-blocks-card-shows-in-the-locked-frame-with-the-org-theme,a-blocks-page-stacks-in-a-narrow-frame,a-blocks-button-confirms-then-sends-its-action-from-the-frame unit=src/jig/specDigest.test.ts` | [ ] | |

**Order and cost.** W0 → W1 (owner reads the trial and locks) → W2 → W3 → W4. No Opus wave: the
compiler's output always passes through the 1b cleaner, which is the security boundary, and BK-R27
fails the run on any cleaner error. About 1.4M tokens in all; one billed Squrell-App run.

**Open questions** (each with a default)

1. **Scenario count.** The spec names one scenario; the playbook asks for 3 to 8. Default: add B2
   and B3 (gap G9, class A). If refused, the phase has B1 only and BK-R70 keeps its snapshot test.
2. **One Squrell-App PR.** W0 cannot merge first without a second billed PR for the fixtures.
   Default: W0 opens the PR as a draft with the strict-red output pasted, and W4 pushes the fixtures
   to the same PR and marks it ready (one billed run). Alternative: W0 merges, W4 is a second PR.
3. **Apply the trial's fixes before the lock?** The 8 Dec run met the bar exactly (85% / 100%) and
   its one systematic failure has a known fix. Default: apply the fixes listed in PP-1c.1 and rerun
   both models once, so the locked grammar is the one measured; lock if the rerun meets the bar.
4. **Which locales `money`/`date` know** (no ICU in vam-spec). Default: a fixed table for `en de fr
   es it nl pt sv da nb fi pl` (separators, symbol position, short month names); any other tag uses
   its language part, then `en`. No new dependency.
5. **How Html CSS is scoped.** Default: wrap the cleaned CSS in one nested rule under the block's
   wrapper class (CSS nesting, supported by every webview 1a tested), re-serialised by lightningcss;
   `:root`/`html`/`body` selectors inside are refused with `html_invalid`.
6. **Where `blocks` compiles.** Default: `vam-spec` feature `blocks`, off by default, so the guest
   build and the other 15 dependants do not pull html5ever and lightningcss.

**Spec gaps and contradictions** (proposed; the spec is not edited here)

- **G1 (class A)** BK-R32/BK-R26: `render(checked, snapshot, theme)` cannot list `Image` files in
  `assets` (BK-R94) or call `vam_page::clean` (BK-R18) without the files, and `ago` needs a clock,
  which BK-R26 forbids reading. Proposed: `render(checked, snapshot, theme, files: &dyn FileSource)`
  with `theme.now`; datetimes shown in UTC (time zones are Later, grammar section 16).
- **G2 (class A)** `theme` in BK-R32/R43 is the orchestrator's `Theme`, which `vam-spec` cannot
  use. Proposed: `blocks::Theme { locale, currency, now }`, filled by the caller from the theme row;
  the tone list moves to `vam-spec` (still one list).
- **G3 (class A)** BK-R15 says "only `base.css` classes", but BK-R70 needs host CSS with container
  queries. Proposed wording: "`base.css` classes and the host CSS in `VAM/spec/page/blocks/`",
  emitted as the page's CSS.
- **G4 (class A)** BK-R29 asks for a screenshot per task "before `blocks.rs` is written", when
  nothing renders Blocks yet; and the 8 Dec run has no per-task HTML tokens. Proposed: screenshots
  added to the fixture in W3 from `render`; HTML tokens from one Sonnet HTML answer per task.
- **G5 (class A, note)** BK-R29/R30 do not say whether the 8 Dec run counts. Proposed: it is the
  history row; the run after the fixes (question 3) is the one the lock reads.
- **G9 (class A)** Proves lines: BK-R70 adds `a-blocks-page-stacks-in-a-narrow-frame`; BK-R22,
  R59, R71 add `a-blocks-button-confirms-then-sends-its-action-from-the-frame`.
- **Notes, no spec change:** grammar.md section 2 says neither schema nor snapshot only warns, the
  spec refuses app pages (BK-R52): the spec wins, grammar.md gets a line. Design section 8 phase 3
  lists "`page_publish` accepting `page.blocks`", which the spec gives to lane 2: the spec wins.
  BK-R27's "generated programs" names no generator: a seeded generator in test code.

**Coverage:** all 81 live BK-R ids are placed (W1: R29, R30; W2: check side; W3: render side; W4:
scenario side of R20, R22, R59, R70, R71). None unplaced.

**Phase close:** all waves merged into the lane; B1 to B3 `active` and strict-green; spec BK-R lines
`met` with PR links and the G-rows in the spec changes table; release on the owner's word, with 1b.
