---
feature: app-look
code: AL (AL6 uses AL-R600 to AL-R699)
lane: feat/app-look
phase: AL6 (size M)
title: Light and dark
status: verified
approved_by: Roshan
approved_at: 2026-12-28 01:53 IST
design: design/app-look-themes.md (approved by Roshan, 2026-12-27 18:22 IST, with yes to its three questions); https://claude.ai/artifact/5ffB3Up9gDJaiFNPcjhX9U
owner_page: https://claude.ai/artifact/5fFi2pam3ixuwvcqjKqzNK
tracker: this file
repos:
  - Squrell-App   # the colours, the frame, the menu, its copies of base.css, runtime.js and the schema
  - VAM           # base.css, runtime.js, the bridge schema, a few lines of blocks.css
depends_on: AL2 (2-look-and-layout.md), built
new_routes: []
changed_routes: []
new_messages:       # spec/page/bridge.schema.json
  - look            # app to frame; approved with the design (section 5 and question 1)
locked_decisions_relied_on:
  - VAM keeps the choices, the Squrell App works out the colours when it draws (design section 2). No dark set is stored (section 5).
  - Documents, slides, print and plain HTML pages stay light. An agent's HTML in a dark app sits on a light panel, and so does the logo (section 4).
  - The message carries mode, contrast and spacing, and never a colour or a style (sections 5 and 6).
  - Good, careful and bad stay green, amber and red. Charts start with the main colour, then up to four calm colours, never red or amber (section 4).
  - The agent writes no script, and a page stays in the locked frame (scope section 10).
  - The names of AL-R201.
---

# AL6: Light and dark

Read against VAM `483dcb8e` and Squrell-App `603161e6`, both with AL2.

- **Blocks page**, **widget** and **box**: as in AL2. The app knows a Blocks page by `isBlocksPage` (`pageFonts.ts`). It covers apps, cards and data cards.
- **Choice**: your mode (`light` or `dark`, worked out from `system` too), contrast (`normal`, `high`) and spacing (`normal`, `compact`).
- **Saved theme**: the answer of `GET /v1/node/theme`, with VAM's default for a value that is missing or not valid.
- **Readable**: at least 4.5 to 1, or 7 to 1 in high contrast.

## Intent

Apps, cards and widgets follow light and dark like the rest of the Squrell App, and an open app keeps what you typed. High contrast and compact spacing join the menu. Every colour stays readable, whatever the company colour is.

## Out of scope

- New theme fields, the five looks, the Look screen, and keeping an open app as it is when the company look changes (AL7). Until AL7, a changed company theme rebuilds an open page, as today (PP-R22).
- A colour per app (AL8). Settings that follow you to another device, and own themes (AL9). AL6 calls no new route.
- `--vam-motion`: AL7 sets it from the `motion` field. Its number for `calm`, which AL2 left to this phase, is 1.5. Nothing sets `--vam-menu` and `--vam-menu-text` yet, because a menu in Clean looks like a box.
- High contrast and compact spacing in the Squrell App's own screens, and in cards drawn by a skill (Jig).
- Following the device's own high contrast setting. A dark version of an agent's picture or of the logo.
- Dark in `try_app`, which draws light as today. The agents' guide: agents pick no colours, so there is nothing to tell them.

## Requirements

"Unit" is a test beside the code. All scenarios are in the Squrell App: `e2e/page-apps.spec.ts`, `e2e/page-frame.spec.ts`, `e2e/pages.spec.ts` and `e2e/dashboard.spec.ts`. VAM's part is style, script and schema, which its units and these scenarios cover.

### The colours

**AL-R600** WHEN the app builds a Blocks page THE SYSTEM SHALL work out four sets of values from the saved theme (light and dark, each in normal and high contrast), and put all four in the document, so that a switch needs no new document. They set the `--vam-*` colours of today and these names of AL-R201: `--vam-link`, `--vam-raised`, `--vam-chart-1` to `--vam-chart-6`, and `--vam-shadow` in dark. One file holds the rules (`pageColours.ts`), with no request to VAM. Any other page gets the saved theme only, as today.
Scenario: `an-app-turns-dark-and-keeps-what-you-typed`; unit `pageColours.test.ts`, `frameDocument.test.ts`. Status: met

**AL-R601** THE SYSTEM SHALL take the backgrounds, text and lines of a set from this table. Boxes, pop-ups and fields (`--vam-surface`, `--vam-raised`) are the first colour, and the page behind them (`--vam-surface-alt`) the second.

| Set | Box | Behind | Text | Quiet text | Lines |
|---|---|---|---|---|---|
| Light | saved | saved | saved | saved | saved |
| Light, high contrast | `#ffffff` | `#f0f0f0` | `#000000` | `#2e2e2e` | `#5c5c5c` |
| Dark | `#161b22` | `#0d1117` | `#eef2f7` | `#9aa7b8` | `#2a333f` |
| Dark, high contrast | `#1c1c1c` | `#000000` | `#ffffff` | `#dcdcdc` | `#a0a0a0` |

So a company's own backgrounds show in light, normal contrast. The other sets are those of the look Clean. WHEN the saved backgrounds are not light (black on one of them is under 7 to 1), or the saved text isn't readable on both, the light set SHALL take all five from VAM's default theme. VAM only checks the text on the first background, so such a theme can be saved today.
Scenario: `an-app-turns-dark-and-keeps-what-you-typed`; unit `pageColours.test.ts` (also random saved themes). Status: met

**AL-R602** THE SYSTEM SHALL make these colours readable on both backgrounds of the set and on a table row under the pointer (the box with 4% of the text colour), as text and as a badge (80% of the colour with 20% of the text colour, on a 12% tint of it): quiet text, links, and good, careful, bad and info. It starts from the colour named here and shifts it in steps of 2% towards black in light, or white in dark, until it passes.

- Links start from the company colour.
- Good, careful, bad and info start from the saved colours in light, normal contrast. In the other sets they start from `#1a7f37`, `#9a6700`, `#cf222e`, `#0969da` in light, and `#3fb950`, `#d29922`, `#ff7b72`, `#58a6ff` in dark.

With VAM's default theme only links change in light, from `#1f6feb` to `#1e6be2`. This ends the exception for links in AL-R202.
Scenario: `text-is-easy-to-read-in-every-look`; unit `pageColours.test.ts` (4,096 company colours in all four sets). Status: met

**AL-R603** THE SYSTEM SHALL draw the main button in the saved company colour and its saved text colour in light, normal contrast. In dark, the button is the company colour, made lighter until it stands out from a box at 3 to 1. In high contrast it is the link colour. In these three sets its text is white or `#10151d`, white first, and the button shifts until its text is readable. WHILE the company colour is locked, the lock SHALL hold the set's own shade, and the link shade for links and `.vam-accent`. The link colour also draws accent words, counts, trend lines, meters, the focus ring, the open tab and the open menu item. In `blocks.css` this is one line: `--b-brand`, which AL2 uses for just these, reads `--vam-link` first. The main button gets its colour from `base.css`. In a page that isn't a Blocks page, the lock stays as today.
Scenario: `text-is-easy-to-read-in-every-look`; `delete-is-red-and-cancel-is-grey-with-a-locked-company-colour` and `a-page-shows-in-the-locked-frame-with-the-org-theme` (the second does not change); `a-locked-company-colour-stays-readable-in-dark` (yellow and navy, locked, dark in both contrasts, also a button in an `Html` block). Status: met

**AL-R604** THE SYSTEM SHALL fill the six chart colours in every set, also in light, where the second series is amber today:

1. The company colour.
2. to 5. Four of these five: blue, aqua, magenta, green, violet (light `#257de0`, `#00b894`, `#ee7fac`, `#008a17`, `#6a4ce2`; dark `#338ced`, `#00a888`, `#e24d8b`, `#0aac23`, `#9887ef`). The one nearest to the company colour is left out. Of all orders of the four, take the one whose two most similar neighbours differ most, with the company colour as the first, over light and dark together. Both choices are made once, from the two sets in normal contrast, and high contrast uses them too. So a series keeps its colour name when you switch.
6. The quiet text colour.

Colours 1 to 5 are shifted as in R602 until they stand out from both backgrounds at 3 to 1, or 4.5 to 1 in high contrast. In normal contrast, two neighbours among them SHALL differ by at least 10 (OKLab distance times 100), also with the two common kinds of colour blindness (Machado 2009, protan and deutan). This difference also decides the order. "Nearest" is by the same distance with normal sight, in the mode where it is smaller.
Scenario: `text-is-easy-to-read-in-every-look`; unit `pageColours.test.ts` (4,096 company colours). Status: met

### Switching

**AL-R610** WHEN the app builds a Blocks page THE SYSTEM SHALL mark its `<html>` with your choice (`data-vam-mode`, `data-vam-contrast`, `data-vam-spacing`), and set `color-scheme` with it, so that it is drawn right from the first moment and its scroll bars and fields match. `PageFrame` reads the choice itself, so every place that shows a page follows: the app view, chat, dashboard, History, old data and pages shared with you. A shared page follows the reader's choice, not the owner's.
Scenario: `widgets-and-cards-turn-dark` (dashboard and chat), `a-shared-app-follows-the-reader`; unit `frameDocument.test.ts`, `PageFrame.test.tsx`. Status: met

**AL-R611** WHEN your choice changes while a Blocks page with the script is open THE SYSTEM SHALL send it one message, `look`, with `mode` (`light`, `dark`), `contrast` (`normal`, `high`) and `spacing` (`normal`, `compact`), all three required and no other field (`x-rate` 5, as `render`). The script sets the three marks and nothing else. The page is not built again: typed text, focus, the open tab, screen and pop-up, and a press that waits all stay, and so does your place, except that compact spacing moves what is above it.
Scenario: `an-app-turns-dark-and-keeps-what-you-typed` (also a pinned app that runs); unit in `runtime.test.ts`, `bridge.test.ts`, `PageFrame.test.tsx`. Contract: `bridge.schema.json`, `look`. Status: met

**AL-R612** WHEN the script gets a `look` with a missing or unknown word THE SYSTEM SHALL ignore the whole message. It SHALL accept it only from the app, like every other message.
Scenario: unit in `runtime.test.ts`. Status: met

**AL-R613** WHEN your choice changes while a page is being built or loads THE SYSTEM SHALL send `look` right after `init`, if the document has an older choice. The app sends none to a page in state `Static` or `Stopped`, and doesn't build it again by itself, so it keeps its look until you press Reload.
Scenario: unit in `PageFrame.test.tsx`. Status: met

**AL-R614** WHEN your choice changes while a widget without the script (`tile`) shows THE SYSTEM SHALL build it again with the new choice and send it no message.
Scenario: `widgets-and-cards-turn-dark`; unit in `PageFrame.test.tsx`. Status: met

**AL-R615** WHILE your mode is `system` THE SYSTEM SHALL follow the device when it turns dark or light, in the same way as R611 and R614.
Scenario: `an-app-follows-the-device`. Status: met

### What stays light

**AL-R620** WHILE the Squrell App is dark THE SYSTEM SHALL draw every page that isn't a Blocks page as today: documents, slides, and cards and apps written as plain HTML. They get no marks and no message, and a change of your choice doesn't build them again.
Scenario: `a-document-stays-light-in-a-dark-app`; unit in `PageFrame.test.tsx`. Status: met

**AL-R621** WHILE a Blocks page is dark THE SYSTEM SHALL draw each `Html` block (`.vam-b-html`) with the light set of the same contrast, on a light panel that is 8 px larger on each side and moves nothing. A piece of the Blocks look inside it, such as a badge, uses the light set too, and so does the lock. For this the app sets the light values and the locked shade on the panel and all in it, and `blocks.css` works out its colour helpers again there.
Scenario: `agent-html-sits-on-a-light-panel` (a badge, a link and a button, with a locked colour). Status: met

**AL-R622** WHILE the Squrell App is dark THE SYSTEM SHALL show the company logo above a page (the label strip) on a small light panel.
Scenario: `a-document-stays-light-in-a-dark-app` (a document shared by someone else); unit in `PageFrame.render.test.tsx`. Status: met

**AL-R623** WHEN a page is printed THE SYSTEM SHALL print it light, with normal contrast and normal spacing, whatever your choice is, on every platform. So the other sets, and their locked shades, stand in `@media not print`, and the print form for the Mac app has no marks.
Scenario: `a-dark-app-prints-light` (a PDF in Chromium equals the one from light); unit `printDocument.test.ts`. Status: met

### Contrast and spacing

**AL-R630** WHEN you open the light and dark menu in the dashboard header THE SYSTEM SHALL show two switches under the three modes, with the heading "Cards and apps": **High contrast** and **Compact spacing**. They are off at first, work with the keyboard, say to a screen reader if they are on, and leave the menu open. The menus on the sign-in and legal pages stay as they are.
Scenario: `high-contrast-and-compact-are-kept-on-the-device`; unit `theme.test.tsx`. Status: met

**AL-R631** WHEN you change contrast or spacing THE SYSTEM SHALL keep both on this device, as it keeps the mode today, and use them at the next start. WHEN a kept value can't be read or isn't one of the words, the app SHALL use `normal`. WHEN it can't be kept, it SHALL hold until the app is loaded again.
Scenario: `high-contrast-and-compact-are-kept-on-the-device`; unit `theme.test.tsx`. Status: met

**AL-R632** WHILE spacing is `compact` THE SYSTEM SHALL use 5/8 of the saved `spaceS`, `spaceM` and `spaceL`, in the unit they are saved in (8, 16 and 32 px become 5, 10 and 20). For this, `blocks.css` takes the margin of a page, the space inside boxes, table cells and list items, and the gaps of pages, screens, cards and forms from these three values, where AL2 has fixed numbers. With the default theme and normal spacing nothing moves by a pixel. A company that saved other spacings sees its boxes follow them. Text, buttons and fields keep their size, so they stay easy to press. The small look under 300 px doesn't change.
Scenario: `high-contrast-and-compact-are-kept-on-the-device` (a table row gets lower, a button doesn't); unit `the_space_follows_the_theme` (VAM). Status: met

**AL-R633** WHILE contrast is `high` THE SYSTEM SHALL keep text at 7 to 1 or more against what is behind it, also on tints, buttons, counts and in the initials of an `Avatar`. In normal contrast the limit is 4.5 to 1. Switched-off controls don't count. The initials use 45% of their colour with 55% of the text colour. AL2's 80% is enough in light (5.16 to 1), but not for high contrast.
Scenario: `text-is-easy-to-read-in-every-look` (default, yellow, navy and red company colours, all four sets, with a pop-up open). It takes the place of `text-in-the-new-look-is-easy-to-read`. Status: met

### The shared files

**AL-R640** WHEN `base.css`, `runtime.js` or `bridge.schema.json` changes THE SYSTEM SHALL keep both copies the same, byte for byte, with new digests and the new script hash in `nginx.conf` and `tauri.conf.json` (AL-R141). In `base.css` only the colour of links and `.vam-accent` changes, both in the normal and in the locked rules: `--vam-link`, else the company colour. The style of a Blocks page stays within the limits of AL-R104.
Scenario: unit `specDigest.test.ts`, `cspHash.test.ts`; VAM unit `the_style_stays_small`. Status: met

## Measured for this spec

In Chromium 159, with AL2's built golden pages, its style with the changes above, `base.css` with its link rules changed, and a copy of `runtime.js` that knows `look`. The frame was put together by hand, not by the app. Files: project files, `app-look/al6/tests`.

- **Colours:** 4,096 company colours in four sets, no failure. Also none in light with 20,000 random saved themes, most of them with unfit backgrounds. Chart neighbours differ by 10.6 or more.
- **On the page:** six golden pages, every screen, a row under the pointer and an open question. With the default and a navy company colour, the lowest was 4.6 in normal and 7.03 in high contrast. An earlier round also had yellow and red. It found badges on a row under the pointer at 6.2 in dark, high contrast, so R602 now counts that row.
- **Lock:** three locked company colours in four sets, on AL2's trial page. The main button and a button in an `Html` block had the right shade, at 4.6 to 1 or more, and paper got the saved colour.
- **Switch:** typed text, focus and the open screen stayed, and the page loaded once. On the trial page the open tab stayed and bad messages did nothing.
- **Print:** on the trial page, background, text colour and margins from a dark, high contrast, compact page were the same as from light. No PDF was compared.
- **Before a page is drawn,** its empty frame showed the dark background of the app, not white.
- **Spacing:** at normal spacing no element of six golden pages moved, at 1000, 640 and 390 px. With compact, `app-layout` got 14% lower at 1000 px and 23% at 640 px. Nothing scrolled sideways.
- **20 widgets** changed in 0.28 to 0.38 s, with the company font and AL2's trial style. The design measured 0.13 s without them.
- **Size:** the four sets are about 3 KB in each document, nothing more is downloaded. The style of `app-menu` grows by 0.2 KB. The whole style is 22,508 of 24,576 bytes before AL6, so about 1.9 KB stay for AL3 and AL4. `card-small` grows from 7,933 to 8,020 of 8,192 bytes.

## Failures and limits

| What happens | What you see |
|---|---|
| The company theme can't be read | VAM's default theme, in light or dark |
| An older VAM | Light and dark work. Compact changes only some gaps, and accent words may be a little weak in dark. A badge inside an agent's HTML can be hard to read there |
| An older Squrell App with a new VAM | Light only, as today |
| A pinned data card | It turns dark at once. The rest of its new style comes at its next refresh, because its page is stored. Until then it is as with an older VAM |
| An agent's picture has a clear background and dark lines | It can be hard to see in dark |
| Two windows of the Squrell App are open | The other window follows at its next load, as with the mode today |
| Your Squrell App is dark already | After the update your cards and apps are dark at once |

## Not proven by these tests

By hand before the release: switching to dark with a half-filled form in the Mac app, on a real iPhone and on Android; the device turning dark by itself in the Mac app; no white flash when a dark app opens; print from dark in the Mac app; 20 widgets on a Mac.

## Delivery

- **Waves:** 1. The colours and their unit tests (R600 to R604), in the app alone. 2. `base.css`, `runtime.js`, the schema and `blocks.css` in both repos (R612, R632, R633, R640). 3. The frame: marks, message, what stays light, print (R610 to R623). 4. The menu (R630, R631). Waves 1 and 2 can run side by side. Wave 3 needs both, wave 4 needs wave 3.
- **Order of release:** the app first, then VAM, as for AL2.
- Make VAM's golden pages again, and copy them to `e2e/fixtures/blocks/`.
- No CI on the lane. Each wave runs its own tests.
- **Notes in shipped specs**, one dated line each under "Spec changes", with the old text kept:

| Rule | Note |
|---|---|
| PP-R16, PP-R18 | The document of a Blocks page holds four sets and three marks (R600, R610); the message `look` (R611) |
| PP-R75 | A tile is also built again when your choice changes (R614) |
| AL-R140 | In Blocks pages the lock holds a shade of the company colour, and links have their own (R603) |
| AL-R200, AL-R220 | Light grey and white are the light set (R601) |
| AL-R201 | The names are set (R600); space follows the theme (R632); accent words use the link colour (R603) |
| AL-R202 | No exception for links (R602); 7 to 1 in high contrast (R633) |
| AL-R233 | The initials' colour (R633) |

## Beyond the design

Approved by Roshan with this spec, 2026-12-28 01:53 IST, all as recommended. No route, table, permission or tool is new. The message was approved with the design.

1. **Chart colours change in light too, already in AL6** (R604). Cards you have get new series colours, and amber and red leave charts. Approved: **yes**.
2. **A company's own backgrounds show only in light, normal contrast** (R601). Dark and high contrast use the backgrounds of Clean, with the company colour. Approved: **yes**.
3. **Compact makes the space smaller, not text, buttons or fields** (R632). Approved: **yes**.
4. **Paper always gets light, normal contrast and normal spacing** (R623). The design says only light. Approved: **yes**.
5. **Smaller rules.** The locked company colour may shift in shade to stay readable (R603). The switches stand in the dashboard's menu only (R630). A stopped page keeps its look until Reload (R613). The initials get a stronger colour (R633). `calm` motion is 1.5 times as long, from AL7. A company with its own spacings sees them in boxes too (R632). A saved theme with dark backgrounds gets VAM's light ones in light (R601).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-28 | R633 | A | build | this wave | Under the pointer AL2 makes a button darker with a filter, which also takes contrast from its text (4.44 with the default colour). Now a soft ring in the button's colour shows instead, and the button and its text stay as they are, in every look. |
| 2026-12-28 | R633 | A | build | this wave | The words in an empty search box or field have the quiet text colour, not the browser's grey. |
| 2026-12-28 | R632 | A | build | this wave | `base.css` takes the size of a plain button from the spaces too, so in compact the app gives the buttons in an `Html` block their normal size back. |
| 2026-12-28 | R603 | A | build | this wave | The empty part of a meter is 12% of the text colour, not the line colour. In high contrast the lines are strong, and the full part could hardly be told from the rest. In light it is the same grey to the eye. |
| 2026-12-28 | R603, R620 | A | build | this wave | `base.css` reads `--vam-link` first, so in a page that isn't a Blocks page the lock sets that name too, to the saved company colour. Else such a page could take the lock off its links. |
| 2026-12-28 | R611, R630 | A | build | this wave | A chat, and an app in its view beside one, have no header, as before. There only the device changes the look while the app is open; the menu does it for the running apps on the dashboard. `an-app-turns-dark-and-keeps-what-you-typed` tests both. |
| 2026-12-28 | R621 | A | build | this wave | A new golden page, `app-html`, has a part written as plain HTML. |
| 2026-12-28 | Measured | A | build | this wave | Built sizes: see the units `the_style_stays_small`. `card-small` has 8,125 of 8,192 bytes. |
| 2026-12-28 | AL-R601, AL-R602 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | With a saved look, the light and dark sets come from the table of the look (AL-R710). |
| 2026-12-28 | AL-R603 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | In Bold's menu the lock holds the menu's text colour (AL-R713). |
