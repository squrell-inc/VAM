# Lane 1 design: Page protocol

Branch `feat/page-protocol` (VAM and Squrell-App) · 8 Dec 2026 · against VAM `193165b`, Squrell-App `d61e7f6`.

## 1. What it solves

Agents cannot write any UI today, and Squrell-App is not safe to host model-written content (no CSP, global Tauri API).
**Decided by Roshan 8 Dec (07:36Z):** pinned cards and app pages are written in **Blocks**, a compact format vamd compiles to clean HTML from host templates and the org theme. Documents and decks stay HTML. ([Rust UI engine page](https://claude.ai/artifact/NBpL9nQr2WunFdY6ih5Edt))
This lane sets the Page format (HTML and Blocks), the cleaner and the Blocks compiler in vamd, the locked frame with our runtime and bridge v1, the org theme, and app hardening. Scope: https://claude.ai/artifact/QpNXv4PQMiAPpgMXnJ4D22

## 2. How it works

```mermaid
flowchart TB
  W["Agent writes index.html, CSS, assets in workspace"] --> PUB["page_publish (lane 2)"]
  PUB --> CL{"vam-page cleaner in vamd"}
  CL -->|"error issues"| ERR["Typed issues back to the agent"]
  CL -->|"CleanPage"| ST["Stored by lane 2"]
  TH[("node_theme and node_theme_fonts")] --> APP
  ST --> APP["Squrell-App PageFrame"]
  APP --> DOC["Build frame document: CSP meta, fonts, theme, base.css, page CSS, body, runtime"]
  DOC --> FR["iframe sandbox, blob URL, opaque origin"]
  FR --> L0["Browser: #id, details, popover, :target, print CSS"]
  FR --> RT["Runtime: screens, toggle, sort, filter, size, print"]
  RT -->|"bridge v1"| VAL{"App validator"}
  VAL -->|"unknown or malformed"| DROP["Dropped, console warn, counter"]
  VAL -->|"open"| CONF["Link-out confirm drawn by the app"]
  VAL -->|"size or scroll"| HOST["App resizes or scrolls"]
  VAL -->|"action"| ACT["onAction handler: lanes 4 and 6"]
```

```mermaid
flowchart LR
  B["Card or app: page.blocks + page.json"] --> BC{"Blocks compiler in vamd"}
  H["Document or deck: index.html + CSS"] --> CL{"vam-page cleaner"}
  BC -->|"Html(...) blocks"| CL
  BC -->|"typed errors with a path"| E["Back to the agent"]
  CL -->|"issues"| E
  BC -->|"HTML from host templates and theme"| P["Clean Page, same frame"]
  CL --> P
```

- Two ways to write a Page, one output. Cards and app pages are Blocks; documents and decks are HTML. Both end as the same clean Page in the same frame, so nothing after publish changes.
- The agent writes ordinary files. Lane 2's `page_publish` reads them and calls the cleaner (`crates/vam-page`).
- The cleaner refuses scripts, redirects, outside addresses and anything over the caps, with typed issues. A clean page comes back as a `CleanPage` (CSS and body split, assets listed by digest).
- The app builds one document: its own CSP meta first, then fonts and theme, then page CSS and body, then our runtime inline. It loads it as a `blob:` URL in a sandboxed frame. The spike confirms blob over `srcdoc` (srcdoc resolves `#id` against the app URL).
- Assets and fonts go in as `data:` URLs, so the frame needs no network at all.
- The frame talks to the app only through bridge v1. Approvals, confirms and link-out are drawn by the app, outside the frame.

```mermaid
sequenceDiagram
  participant A as Agent
  participant V as vamd
  participant P as Squrell-App
  participant F as Frame runtime
  A->>V: page_publish path (lane 2)
  V->>V: vam_page::clean
  V-->>A: version id, or "invalid page:" issues
  P->>V: GET page version and assets (lane 2), GET /v1/node/theme
  P->>F: blob document with CSP, theme, page, runtime
  F->>P: ready {runtime}
  P->>F: init {mode, readOnly, restore}
  F->>P: size {height}
  F->>P: open {url}
  P->>P: confirm drawn by the app, frame inert
  F->>P: action {name, values, clickId, state}
  P-->>F: result {clickId, ok, message}
```

```mermaid
stateDiagram-v2
  [*] --> Building
  Building --> Loading: blob URL set
  Building --> Refused: format newer than app
  Loading --> Ready: ready received
  Loading --> Static: no ready in 3 s
  Ready --> Ready: valid message
  Ready --> Inert: app dialog open
  Inert --> Ready: dialog closed
  Ready --> Stopped: over 100 dropped messages
  Ready --> Building: theme change or reload
  Static --> Building: user presses reload
```

`Static` still shows the HTML and CSS; only runtime features are off.

## 3. Data

| Table | Field | Type | Written by |
|---|---|---|---|
| `node_theme` | `id` | INTEGER PK, CHECK id = 1 | vamd on `PUT /v1/node/theme` |
| | `theme_json` | TEXT, at most 96 KiB | same |
| | `updated_at` | INTEGER (unix s) | same |
| | `updated_by` | TEXT (user id) | same |
| `node_theme_fonts` | `name` | TEXT PK, slug `[a-z0-9-]{1,48}` | vamd on font upload |
| | `family`, `style` | TEXT; style `normal` or `italic` | same |
| | `weight` | INTEGER 100 to 900 | same |
| | `digest`, `bytes` | TEXT sha256 hex, INTEGER | same |
| | `woff2` | BLOB, at most 2 MiB | same |
| | `created_by`, `created_at` | TEXT, INTEGER | same |

Same single-row pattern as `node_notify_settings` (`node_notify.rs:151-162`). No page tables: lane 2 stores `CleanPage`.

`theme_json` (closed names; unknown names refused):

```json
{"tokens": {"brand": "#1F6FEB", "brandText": "#FFFFFF", "surface": "#FFFFFF", "surfaceAlt": "#F6F7F9",
  "text": "#1A1D21", "muted": "#5B6470", "border": "#E3E6EA", "success": "#1A7F37", "warning": "#9A6700",
  "danger": "#CF222E", "info": "#0969DA", "fontBody": "Hanken Grotesk", "fontHeading": "Hanken Grotesk",
  "fontMono": "IBM Plex Mono", "radius": "8px", "spaceS": "8px", "spaceM": "16px", "spaceL": "32px"},
 "logo": "data:image/svg+xml;base64,...", "locked": ["logo", "brand"]}
```

Each token becomes `--vam-<kebab-name>` (for example `--vam-brand`, `--vam-font-body`, `--vam-space-m`).

`CleanPage` (Rust struct in `vam-page`, serde camelCase; lane 2 stores it as is):

| Field | Type | Meaning |
|---|---|---|
| `format` | u32 = 1 | Page format version |
| `title`, `lang` | String, Option | From `<title>`, `<html lang>` |
| `css` | String | All page CSS in source order: `<style>` blocks, then linked local `.css` files inlined |
| `body` | String | Body re-serialised from the allowlisted tree |
| `assets` | `[{path, digest, mime, bytes}]` | Files the page uses, checked by magic bytes |
| `fonts` | `[String]` | Font families the page names |
| `actions` | `[String]` | `data-vam-action` names (lane 4 checks them against its manifest) |
| `warnings` | `[PageIssue]` | Lint, never blocking |

## 4. Interfaces

### 4.1 Page format rules (format 1)

| Rule | Detail |
|---|---|
| Files | One entry HTML file (lane 2 passes its path) plus files under the same folder. Relative paths only, no `..`, no leading `/` |
| Elements | Standard HTML body and text elements, tables, lists, forms (`form input select option optgroup textarea label button fieldset legend datalist output meter progress`), `details summary dialog`, `figure figcaption picture img`, `time abbr mark small sub sup code pre kbd`, `style title`, `link rel=stylesheet` to a local `.css` file (inlined, then removed) |
| Inline SVG | `svg g path rect circle ellipse line polyline polygon text tspan defs use symbol linearGradient radialGradient stop clipPath mask pattern filter fe* title desc animate animateTransform animateMotion`. `href` only `#id`. `animate`/`set` may not target `href` or `on*` |
| Refused elements | `script noscript iframe frame object embed applet base meta template portal canvas video audio source track foreignObject math`, any `link` but local stylesheets |
| Attributes | Global: `id class style title lang dir hidden tabindex role aria-* data-* popover popovertarget popovertargetaction`. Per element as HTML defines (for example `img src alt width height loading`, `input type name value required min max step pattern ...`, `details open name`). Refused: `on*`, `action formaction target ping srcdoc http-equiv srcset` |
| Links | `href="#id"` kept. `http(s):` and `mailto:` kept but rewritten to `data-vam-href`; the runtime sends `open`. Any other scheme or a relative page link is an error |
| Images and fonts | `src`, CSS `url()` and `@font-face src` must be a workspace asset or a `data:image/*` URL of at most 32 KiB. Types: PNG, JPEG, WebP, GIF, AVIF, SVG (cleaned with the SVG rules), WOFF2 |
| CSS | Free, parsed with lightningcss. Refused: `@import`, `@namespace`, outside `url()`, setting any `--vam-*` property, `!important` in `style` attributes. Warned: font family not bundled, uploaded or in the page; Chromium-only features (`field-sizing`, `interpolate-size`, page margin boxes) |
| Reserved attributes | `data-vam-*` only from the list in 4.3; others are an error |
| Logo | `<img data-vam-logo alt="...">` with no `src`; the app fills it from the theme |

| Cap | Default |
|---|---|
| HTML entry file, CSS total | 512 KiB, 128 KiB |
| Elements (with SVG), depth | 5 000, 32 |
| Assets per page, total | 40, 20 MiB |
| One image, one font | 5 MiB, 2 MiB |
| Inline `data:` URL | 32 KiB |

Callers may pass smaller caps (lane 2 for cards). Byte caps are checked before parsing.

### 4.2 Cleaner (Rust)

New crate `crates/vam-page`: pure, no I/O, no async. Deps: `html5ever` + `markup5ever_rcdom` 0.38 (already in `Cargo.lock`), `lightningcss` with `visitor`.

```rust
pub trait FileSource { fn read(&self, path: &str) -> Option<Vec<u8>>; }
pub fn clean(entry: &str, files: &dyn FileSource, opts: &CleanOptions) -> Result<CleanPage, Vec<PageIssue>>;
pub const INVALID_PAGE_PREFIX: &str = "invalid page: ";
```

`CleanOptions { limits, allowed_fonts }`. vamd adds `orchestrator/src/page_clean.rs`: a `FileSource` over the workspace head (read cap from `vam-storage`), run in `spawn_blocking` with a 2 s budget and `catch_unwind`. Lane 2 calls it at publish. The output is always re-serialised from the allowlisted tree, so anything missed by a rule is dropped, not passed.

`PageIssue` JSON: `{"kind": "OutsideAddress", "severity": "error", "file": "index.html", "line": 12, "col": 5, "message": "...", "fix": "save the image in the workspace and use a relative path"}`. HTML gives line only; CSS gives line and column.

Error kinds: `NotUtf8 TooLarge TooManyElements TooDeep ElementNotAllowed AttributeNotAllowed ScriptNotAllowed EventAttribute Redirect OutsideAddress BadScheme AssetMissing AssetType AssetTooLarge TooManyAssets CssImport CssParse ReservedVariable ReservedAttribute BadActionName`. Warning kinds: `MissingAlt UnlabeledInput UnknownFont ChromiumOnly HeadingOrder`.

No new built-in tool: lane 2's `page_publish` returns the issues. A separate check tool is in Later.

### 4.2b Blocks compiler (cards and app pages)

New module `vam-spec/src/blocks.rs` (parser, checker, renderer). Format `blocks/1`. Full grammar: project files `rust-ui/research/blocks/grammar.md`; summary and reasons: `rust-ui/research/blocks/report.md` (approved by Roshan 8 Dec 09:05Z).

- **Shape.** One `name = Component(...)` per line, entry `root = Page(...)`, `#` comments, double quotes, commas required. Only the 1 to 3 required props go by position; all others are named. Duplicate names and unknown props are errors.
- **29 components.** Layout: Page, Section, Row, Column, Grid, Tabs, Tab. Content: Heading, Text, Stat, Badge, Progress, KeyValue, Image (workspace file only), Link (host confirm). Data: Table, Col, List. Charts: BarChart, LineChart, PieChart (server SVG). Actions: Form, Input, Number, Select, Date, Toggle, Button. Escape: Html.
- **Values are paths, never code.** `data.x` reads the snapshot; `item.x` only inside a Table, List or chart. Six format calls (`money number percent date datetime ago`), `"{path}"` inside strings, tone maps (`{paid: "success"}`). Operators only in `when:`. No ternary, arithmetic, aggregates, `Each` or `$state`: totals come from the handler's snapshot.
- **Schema.** `data.*` paths are checked against `page.json` `schema` if given, else inferred from `snapshot.json`. An app page needs at least one of the two, or publish fails. Cards need a `page.json` only when they have actions.
- **Actions** are checked at publish against `page.json`: name, each sent field, required inputs, types, enum options. `confirm:` compiles to an HTML popover two-step (no runtime change).
- **Html** blocks are cleaned by 4.2, static (no data, no actions), CSS scoped to the block; in cards at most 8 KiB.
- **Theme.** Tokens only: `tone` has 7 values (Jig's 5 + `accent`, `muted`), `size` and `gap` 3. A colour-like prop is an error naming the token. `money` and `date` use two new theme fields, `locale` and `currency` (defaults `en`, `EUR`); `money(v, "USD")` overrides.
- **Layout.** No sizes. Under 520 px Rows stack, Grids go to one column (two for Stats), Tables scroll sideways.
- **Caps.** App: 400 statements, 2 000 nodes, 64 KiB. Card: 80, 400, 16 KiB. Depth 16, lists 60/40, 12 columns, 3 row actions, 32 fields, 8 tabs, 6 series, rows painted 50 by default (max 200).
- **Errors** for one repair round: `path + code + line:col + message + fix`, at most 20 per round, about 40 named codes, `JigError` path style.
- **Render at open, on the server.** vamd renders a Blocks page with the latest snapshot when lane 2's page-version GET is called, and again after each action (lane 4), so charts and formats come from one Rust formatter and the frame needs no fill logic. Output is plain page HTML from host templates in `VAM/spec/page/blocks/`, with `data-vam-action` on forms and buttons; the cleaner still runs on it. The catalog digest is stored per page version.
- **Evolution.** Additive only: new components and named props. Renames, removals or new positional slots need `blocks/2`.
- **Edits** use the existing `edit_file` on `page.blocks`; patch-by-name is later.
- Blocks is not Jig. Jig stays frozen; Blocks only copies its path style and tone names.

### 4.3 Runtime (declarative actions)

One plain JS file, ES2020, no build step, about 400 lines: `VAM/spec/page/runtime.js`. It reads only `data-vam-*` attributes, never globals by id.

| Attribute | On | Does |
|---|---|---|
| `data-vam-screen="name"` | section | Only one screen shows; first is default |
| `data-vam-go="name"` | button, a | Switches screen |
| `data-vam-toggle="id"` | button | Toggles `hidden` on the element; sets `aria-expanded` |
| `data-vam-sort` | table | Header click sorts rows (number or text) |
| `data-vam-filter="id"` | input | Hides rows or children of `#id` whose text does not match |
| `data-vam-ask="text"`, `data-vam-ask-name="name"` | button | Only from the Blocks piece `Ask` in an app (TD-R52); a real press sends `ask` |
| `data-vam-href="url"` | a | Written by the cleaner; click sends `open` |
| `data-vam-action="name"` | form, button | Sends `action`; form sends its named fields, button its `name`/`value`. Disables while pending; on error restores field values and writes the message as text into `[data-vam-message]` |
| `data-vam-logo` | img | Filled by the app |

Also: auto height (ResizeObserver), `#id` clicks in auto-height mode become `scroll`, and print mode (class `vam-print`: all screens shown, `details` opened, then `window.print()`). State (screen, toggles, sort, filter) lives in memory only.

### 4.4 Bridge v1

Every message: `{"vam": "bridge", "v": 1, "type": "...", ...}`. Names `[a-z][a-z0-9_.-]{0,63}`.

| Direction | Type | Fields | Rate |
|---|---|---|---|
| frame to app | `ready` | `runtime` (sha256 of runtime.js) | once |
| frame to app | `size` | `height` (px, clamped 40 to 20 000) | 30/s |
| frame to app | `scroll` | `y` (px from frame top) | 10/s |
| frame to app | `open` | `url` (http, https, mailto; at most 2 048 chars) | 1/s |
| frame to app | `action` | `name`, `values` (flat object, JSON at most 16 KiB), `clickId` (uuid), `state {screen, scrollY}` | 5/s |
| frame to app | `ask` | `text` (at most 200 chars), `name` (at most 100) optional; one line, no control characters and none that can't be seen. Added 2026-12-27 within v1, on Roshan's word (TD-R53) | 1/s |
| app to frame | `init` | `mode` (`auto` or `fixed`), `readOnly` (bool), `restore {screen, scrollY}` optional | once per load |
| app to frame | `print` | none | 1/s |
| app to frame | `result` | `clickId`, `ok` (bool), `message` (text, at most 1 KiB) optional | per action |
| app to frame | `slide` | `n` (1-based slide number; decks only, ignored by other kinds) | 10/s |

App accepts only when `event.source === frame.contentWindow`, `event.origin === "null"`, envelope, type and fields match, and the rate holds. The runtime accepts only from `window.parent`. `action` with `readOnly` or no `onAction` gets `result {ok: false, message: "Actions are not available here"}`. A reload after an action is the app rebuilding the document with `restore`; no message. A theme change is not a message: the app rebuilds the document (state diagram). **Tile mode** (display-only cards in chat and on the dashboard, that is cards with no actions): the app mounts the cleaned page with no runtime, so no `ready` is expected, the frame never enters `Static` and shows no reload banner; it has a fixed size. Cards with actions mount with the runtime as usual. Added 8 Dec with Roshan's approval of "go to slide" and the Blocks research. Any later message is bridge v2, except `ask`; the app then speaks both.

### 4.5 Frame, theme delivery and app hardening

- `PageFrame` (Squrell-App `src/pageframe/`): `<iframe sandbox="allow-scripts allow-forms allow-modals" referrerpolicy="no-referrer" title="...">`. Flags live in one constant; a test fails on `allow-same-origin`, `allow-top-navigation*`, `allow-popups*`, `allow-downloads`, `allow-pointer-lock`, or any `allow=`. `allow-forms` is needed for the `submit` event; `form-action 'none'` blocks the send. `allow-modals` is for `print()`.
- Frame CSP meta (first in head): `default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; script-src 'sha256-<runtime>'; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; object-src 'none'`.
- Document order: CSP meta, `@font-face` (`data:`, only fonts named in `fonts`), `@layer vam.locked, vam.base;`, theme variables and `base.css` in `vam.base`, locked items as `!important` in `vam.locked`, page CSS unlayered, body, runtime. So page CSS beats the base sheet but never a locked item.
- Locked logo: the app also draws it in the label strip above the frame. Locked brand: `--vam-brand` and the base rules for links, buttons and `.vam-accent` cannot be overridden.
- Label strip outside the frame: agent name and "Made by an agent". The frame is `inert` while an app dialog is open; dialog buttons arm after 0.5 s.
- `spec/page/` in VAM: `runtime.js`, `base.css`, `bridge.schema.json`, `fonts.json` (bundled list). Vendored into Squrell-App `src/pageframe/spec/` with a digest test, like `src/jig/spec` (`specDigest.ts`).
- Bundled fonts: 12 OFL WOFF2 Latin files in Squrell-App `public/fonts/`, including Hanken Grotesk, which replaces the Google Fonts link (`index.html:7-11`).
- Web CSP (`nginx.conf`, report-only for one release, then enforced): `default-src 'self'; script-src 'self' 'sha256-<runtime>'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; font-src 'self' data:; connect-src 'self' https:; frame-src blob:; object-src 'none'; base-uri 'none'`, plus the header `X-Frame-Options: DENY`. The runtime hash is needed here because blob frames inherit the parent policy. No `frame-ancestors`: WebKit applies an inherited `frame-ancestors` to the blob page frame, so the runtime never starts (`'self'` fails too); `X-Frame-Options` is a response header that the frame does not inherit (owner, 2026-12-08).
- Desktop (`tauri.conf.json`): same CSP plus `ipc: http://ipc.localhost` in `connect-src` (Tauri has no report-only, so it is enforced and checked in the spike), `devCsp` for Vite, and `withGlobalTauri: false`. The app only tests `"__TAURI__" in window` alongside `__TAURI_INTERNALS__`, so nothing breaks.

### 4.6 Theme routes

| Route | Scope | Request | Response | Errors |
|---|---|---|---|---|
| `GET /v1/node/theme` | `node:read` | none | `{tokens, logo?, locked, fonts: [font], bundledFonts: [String], updatedAt?}`; VAM default when unset | 401, 403 |
| `PUT /v1/node/theme` | `users:admin`, `Idempotency-Key` | theme JSON (3) | same as GET | 400 `InvalidContract` (unknown name, bad hex, contrast under 4.5:1 for text/surface and brandText/brand, unknown font, logo over 64 KiB or bad type, `locked` outside `logo`/`brand`), 403 |
| `GET /v1/node/theme/fonts` | `node:read` | none | `{fonts: [{name, family, weight, style, digest, bytes, createdAt}]}` | 401, 403 |
| `PUT /v1/node/theme/fonts/{name}?family=&weight=&style=` | `users:admin`, `Idempotency-Key` | raw WOFF2, `Content-Type: font/woff2` | font record | 400 not WOFF2 (magic `wOF2`) or family clashes with a bundled one, 413 over 2 MiB, 409 over 24 fonts |
| `GET /v1/node/theme/fonts/{name}` | `node:read` | none | WOFF2 bytes, `ETag: digest` | 404 |
| `DELETE /v1/node/theme/fonts/{name}` | `users:admin` | none | 204 | 404, 409 if a theme token names it |

## 5. Permissions and safety

- Any signed-in user may read the theme and fonts; only `users:admin` (org admin, operator) may change them.
- The frame cannot read the token (opaque origin), call vamd (bearer only, `auth.rs:342`), use Tauri IPC (Tauri 2.12.3 blocks frames; opaque origin avoids the Windows same-origin exception), load anything (CSP), or navigate off (cleaner removes links, meta refresh and form actions).
- Refused at publish: every error kind in 4.2, as a tool result starting `invalid page: ` with the issue list.
- Refused in the app: bridge messages that fail the validator; dropped with a console warning. After 100 drops the frame stops listening.
- Receipt: theme and font changes write an audit record (actor, route, changed token names, font digest). The cleaner issue count goes on lane 2's publish record. Bridge drops stay in the app.

## 6. Failure paths

| Case | What happens |
|---|---|
| Cleaner panics or exceeds 2 s | `page check failed, try again` tool result; the page is not stored; logged |
| Input over a byte cap | `TooLarge` before parsing |
| Runtime blocked (hash mismatch, old webview) | No `ready` in 3 s: state `Static`, HTML and CSS still show, banner with reload |
| Page `format` newer than the app | `Refused`: "Update the app to view this page" |
| Theme row unreadable | VAM default theme; error logged |
| Brand font deleted after publish | Fallback font stack; no error |
| Theme changes while open | Frame rebuilt with `restore` |
| Bridge flood | Rate drop, then `Stopped` |
| `print()` does nothing (macOS frame) | Spike decides the fallback (9, question 8) |
| Revoked agent, deleted Space | Lane 2 decides if the page still shows; the frame only renders what it gets |

## 7. What it changes in existing designs

| Item | Relation | Note |
|---|---|---|
| `design/jig.md:11` "it does not write UI" | Deviates | True for Jig, not for Pages. Approved 8 Dec |
| `design/jig.md:28` rule 1, `:41` "not building" | Extends | Stays true for Jig; add a line pointing to Pages |
| Jig catalog, IR, `src/jig/` painter, host cards | Builds on | No change |
| `vam-spec/src/outbox.rs:62` `SHOW_JIGS` | Builds on | Unchanged; pages go through lane 2's tool |
| `node_notify.rs` settings pattern | Builds on | Same single-row table and GET/PUT shape |
| `spec/jig` + `specDigest.ts` vendoring | Builds on | Same for `spec/page` |
| `nginx.conf`, `tauri.conf.json` | Extends | CSP added, `withGlobalTauri` off |
| `index.html:7-11` Google Fonts | Extends | Self-hosted Hanken Grotesk |
| `deny.toml` | Deviates | MPL-2.0 exception for `lightningcss` (and `cssparser`). **Your choice (open)** |
| Blocks as a second Page source format (`blocks/1`) | Extends | Decided by Roshan 8 Dec 07:36Z for cards and app pages |
| `page` catalog kind (ship Pages in the marketplace) | Not in this lane | **Your choice (open)**, waits for lane 4 |
| Model-written UI for Pages | Deviates | **Your choice (open)**, approved direction 8 Dec |

## 8. Phases

1. **Frame spike and first hardening.** Results table for the three webviews (blob vs srcdoc, `#id` and `:target`, `popover`, `details name`, `:has()`, `submit` under `allow-forms` + `form-action 'none'`, `print()` in a frame, IPC unreachable, inherited CSP with the runtime hash, `data:` fonts); `withGlobalTauri` off; web CSP report-only. Size S. Depends on nothing. Split because it fixes the delivery and print path, and report-only needs a release in the field.
2. **Page protocol.** `vam-page` cleaner and `page_clean.rs`; `spec/page` runtime, base sheet, bridge schema; `PageFrame`, validator, link-out confirm; theme tables and routes; bundled fonts; CSP enforced on web and desktop. Size M. Depends on phase 1.
3. **Blocks compiler.** Starts with the grammar trial (20 tasks, at least 2 models; lock bar: 85% pass first try, 95% after one fed-back round) before `blocks/1` is locked; then `blocks.rs`, host templates for 29 components, render at open, server SVG charts, `page_publish` accepting `page.blocks`. Size S to M. Depends on phase 2 (cleaner for `Html` blocks, frame, theme). Split because phase 2 is already M and the grammar check must come before code.

## 9. Questions

1. Page rules as in 4.1 (HTML and CSS, inline SVG, no script, no outside addresses, caps)? **Your choice (open).** Recommended: yes.
2. Bridge v1 as in 4.4, versioned from day one? **Your choice (open).** Recommended: yes.
3. Theme and brand font routes as in 4.6? **Your choice (open).** Recommended: yes.
4. Font bytes `GET` and `DELETE` routes beyond "upload and list"? **Your choice (open), found in design.** Recommended: yes; the app needs the bytes to inline them.
5. Who may set the theme? **Your choice (open), found in design.** Recommended: `users:admin` (org admins), not `brokers:admin` (operator only) as `node_notify` uses.
6. `lightningcss` is MPL-2.0. Add a `deny.toml` exception like `webpki-roots`? **Your choice (open), found in design.** Recommended: yes; there is no mature MIT CSS parser in Rust.
7. Which items may an org lock? Recommended: logo and brand colour only.
8. If `print()` fails in a macOS frame, the fallback? Recommended: spike decides; if needed, a Tauri command that prints a print-only window (would be **Your choice (open), found in design**).
9. Where does the runtime live? Recommended: `VAM/spec/page/`, vendored with a digest test.
10. The one-day compact components test? Recommended: no longer a gate. Blocks is decided, so it becomes the grammar check at the start of phase 3, to fix names and argument style before the format is locked.
11. Refuse or strip on a rule break? Recommended: refuse with issues, so the stored page is what the agent wrote; still re-serialise from the allowlist.
12. `connect-src` on web? Recommended: `'self' https:` for now, because the app may call a user-chosen node host (`apiClient.ts:197`); narrow later.
13. `page` catalog kind for shipping Pages in the marketplace? **Your choice (open).** Recommended: decide with lane 4, not in this lane.

## 10. Please confirm

Please confirm the page rules, bridge v1, the theme and font routes, and the open choices 4 to 6.

## Appendix: Code re-checked on main

| Cite | On main today |
|---|---|
| VAM `design/jig.md:11`, `:28`, `:41` | Same text and lines |
| VAM `crates/vam-spec/src/outbox.rs:62` | `SHOW_JIGS = ["vam.progress"]`, same |
| VAM `crates/vam-orchestrator/src/node_notify.rs` | Struct now at `:38` (research `:36-46`); table `:151-162`; routes `api/node_notify.rs:21`, PUT needs `BROKERS_ADMIN_SCOPE` (`:61`) |
| VAM `crates/vam-spec/src/jig.rs` digest files | Moved: `FILES` at `:40`, `catalog_digest` at `:361` (research `:25-47`) |
| VAM `api/auth.rs:342` | `bearer_auth_middleware`, bearer only, same |
| VAM `keys.rs:59-71` | `ORG_ADMIN_SCOPES` has `users:admin`, not `brokers:admin` |
| VAM `Cargo.lock:1462`, `:2107` | `html5ever` 0.38.0, `markup5ever_rcdom` via `htmd`; no `ammonia`, `lightningcss`, `cssparser` |
| VAM `deny.toml:10-31` | No MPL-2.0 except `webpki-roots` |
| VAM `docs/api/openapi.yaml:288` | `/v1/node` (path differs from some research notes) |
| Squrell-App `nginx.conf` | No CSP, `/v1/` proxied same-origin, same |
| Squrell-App `src-tauri/tauri.conf.json:13`, `:22` | `withGlobalTauri: true`, `csp: null`, same |
| Squrell-App `src-tauri/src/lib.rs:2514` | `generate_handler!` moved (was `:2487`); about 140 commands now (was 113) |
| Squrell-App `src-tauri/Cargo.lock:4206`, `:5797` | tauri 2.12.3, wry 0.57.0, same |
| Squrell-App `src/types/vam.ts` | Token writes moved to `:738`, `:751`, refresh `:677`, `:679` (was `:666`, `:727`) |
| Squrell-App `src/hooks/useOAuthDeepLink.ts:103` | Drops messages not from the app origin (was `:101-108`) |
| Squrell-App `index.html:7-11` | Google Fonts link, same |
| Squrell-App `src/jig/paint.ts:21`, `src/jig/specDigest.ts` | 2 000-node cap; vendoring digest pattern |
| Squrell-App `src/services/apiClient.ts:197`, `AppUpdaterContext.tsx:29` | New finding: web fetches a user-set host and an S3 URL, so `connect-src` needs `https:` |

## Later, tracked

- `page_check` built-in tool and `vam page check` CLI.
- Dark theme variant and per-App themes; more lockable tokens.
- `data-vam-copy`, `data-vam-time`, CEL computed values.
- Bridge and format version in `GET /v1/node`.
- Separate frame origin per node; capability asset URLs.
- Server PDF; media (`video`, `audio`) assets; MathML.
- Moving tokens out of `localStorage`.
