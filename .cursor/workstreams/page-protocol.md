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
