---
feature: app-look
code: AL (AL7 uses AL-R700 to AL-R799)
lane: feat/app-look
phase: AL7 (size M)
title: Company look
status: shipped
approved_by: Roshan
approved_at: 2026-12-28 09:43 IST
design: design/app-look-themes.md (approved by Roshan, 2026-12-27 18:22 IST, with yes to its three questions); https://claude.ai/artifact/5ffB3Up9gDJaiFNPcjhX9U
owner_page: https://claude.ai/artifact/8Q8C8YdwDuos9SeH1v5BB1
tracker: this file
repos:
  - VAM           # two theme fields, a few lines of blocks.css
  - Squrell-App   # the five looks, the Look screen, one desktop command, the web upload limit
depends_on: AL6 (6-light-and-dark.md), built. Shares files with AL3 (see Delivery)
new_routes: []
changed_routes:
  - GET /v1/node/theme   # answers `look` when saved, and `motion`; approved with the design (section 6)
  - PUT /v1/node/theme   # takes `look` and `motion`; approved with the design
new_messages: []
locked_decisions_relied_on:
  - VAM keeps the choices, the Squrell App works out the colours when it draws. No dark set is stored (design sections 2 and 5).
  - Admins write the theme (`users:admin`), and everyone with `node:read` reads it.
  - An open app keeps the old look until it is opened again (design question 2, changes PP-R22).
  - Documents, slides, print and plain HTML pages stay light and get no look. The brand lock stays for them.
  - Text is at least 4.5 to 1, or 7 to 1 in high contrast (AL-R602, AL-R633).
---

# AL7: Company look

Read against VAM `b56aa0c0` and Squrell-App `99f02d26`, both with AL6.

- **Blocks page**, **widget**, **box**, **set**, **saved theme**: as in AL6. An **app** is a Blocks page of kind `app`, with or without a menu.
- **Look**: one of `clean`, `paper`, `soft`, `slate`, `bold`.
- **Title part**: `.vam-b-head`, the top of a page. In an app with a menu it stands above or beside the menu.

## Intent

An admin picks one of five looks, a colour, a logo and a font on a new **Look** screen, sees them on one of their own apps in light and dark, and saves. Every app and card of the company then has that look. An app that is open stays as it is until it is opened again.

## Out of scope

- A colour per app and the field `appAccents` (AL8). Personal settings, own themes and the field `ownThemes` (AL9). Each field comes with the phase that reads it, so no switch does nothing.
- Looks for documents, slides and plain HTML pages. They use the saved colours, logo and fonts as today.
- Changing backgrounds, text colour, corners or spacing one by one. A second logo for dark. Asking the assistant to change the look. All three are tracked in the design.
- Other languages, currency and locks on the Look screen. A save keeps them as they are.
- `try_app` draws light and Clean, as today. Older versions of VAM or of the app.

## Requirements

"Unit" is a test beside the code. Scenarios with a YAML name are in VAM's `e2e/scenarios/`. All others are Playwright tests in the Squrell App: `e2e/look-screen.spec.ts` (new), `e2e/page-apps.spec.ts`, `e2e/dashboard.spec.ts` and `e2e/pages.spec.ts`.

### What VAM keeps

**AL-R700** WHEN an admin sends `look` (one of the five) or `motion` (`normal`, `calm`, `none`) in `PUT /v1/node/theme` THE SYSTEM SHALL save it with the rest of the theme, answer it in every `GET` that follows, and name the changed field in the audit record. A `PUT` replaces the whole theme, as today, so a field that is left out is unset. (changed by FA-R201)
Scenario: `an-org-admin-picks-a-look-and-every-member-reads-it` (YAML, new); unit in `node_theme.rs` for the names in the audit record. Contract: `openapi.yaml`, `PutNodeThemeRequest`, `NodeTheme`. Status: met

**AL-R701** WHEN no look is saved THE SYSTEM SHALL answer the theme without `look`. WHEN no motion is saved it SHALL answer `motion: normal`.
Scenario: `an-org-admin-picks-a-look-and-every-member-reads-it` (YAML); unit in `node_theme.rs`. Contract: `NodeTheme`. Status: met

**AL-R702** WHEN `look` or `motion` is any other value THE SYSTEM SHALL refuse the whole `PUT` with 400, name the field, and change nothing.
Scenario: `a-theme-that-breaks-the-rules-is-refused` (YAML, two more cases, which check that the message names the field). Contract: 400 of `PUT /v1/node/theme`. Status: met

### The five looks

**AL-R710** WHEN a look is saved THE SYSTEM SHALL draw every Blocks page with the values of this table, and ignore the saved backgrounds, text, lines, corners and state colours there. The company colour, its text colour, logo, fonts and spaces come from the saved theme. So a look that is saved without the Look screen keeps the saved fonts, not its own. WHEN no look is saved, the page SHALL be drawn as in AL6.

| Look | Light: behind, box, text, quiet text, lines | Dark: the same five |
|---|---|---|
| Clean | `#f6f7f9` `#ffffff` `#1a1d21` `#5b6470` `#e3e6ea` | `#0d1117` `#161b22` `#eef2f7` `#9aa7b8` `#2a333f` |
| Paper | `#f7f3ea` `#fffdf8` `#2b2620` `#6b6153` `#e2d9c7` | `#171411` `#211d18` `#f3ede2` `#b3a796` `#3a332a` |
| Soft | `#f3effb` `#ffffff` `#2a2140` `#665b80` `#ece5f8` | `#14101f` `#1e182c` `#f1ecfb` `#aca0c6` `#332a4a` |
| Slate | `#ffffff` `#ffffff` `#111827` `#59616e` `#cfd4dc` | `#0b0c0e` `#121417` `#f3f4f6` `#a0a7b3` `#363b44` |
| Bold | `#f7f5f3` `#ffffff` `#231a16` `#6a5c55` `#e8e0db` | `#141110` `#1e1917` `#f6f0ed` `#b5a59d` `#3a302c` |

| Look | Suggested colour | Corners | Shadow in light | Own fonts: text, headings | Special |
|---|---|---|---|---|---|
| Clean | `#1f6feb` | 8px | as AL2 | Hanken Grotesk, both | none |
| Paper | `#2f6b4f` | 4px | none | Hanken Grotesk, Source Serif 4 | none |
| Soft | `#7a4fd0` | 14px | `0 8px 22px -14px rgb(60 30 120 / 0.4)` | Hanken Grotesk, both | boxes have no line (R712) |
| Slate | `#334155` | 2px | none | IBM Plex Sans, both | none |
| Bold | `#b83a12` | 9px | as AL2 | Hanken Grotesk, both | menu in the company colour (R713) |

In dark, the shadow is that of AL6, or none for Paper and Slate. Good, careful, bad and info start from the built-in colours of AL-R602. The high contrast sets of AL-R601 are the same for every look, without a shadow.
Scenario: `each-look-has-its-own-colours-and-shape`; unit `pageColours.test.ts`, `frameDocument.test.ts`. Status: met

**AL-R711** THE SYSTEM SHALL keep every rule of AL-R602, R603, R604 and R633 in all five looks, in light and dark, with any company colour, also in a menu, a pop-up and a widget.
Scenario: `text-is-easy-to-read-in-every-look` (five looks, four company colours, four sets, a question open in the title part, and a widget); unit `pageColours.test.ts` (4,096 company colours, five looks, four sets). Status: met

**AL-R712** WHILE the look is Soft THE SYSTEM SHALL draw boxes without a line, by a new theme name `--vam-line` (default 1px) that `blocks.css` reads as the width of a box's line. In a widget, in high contrast and on paper the line SHALL stay, because a box has no other edge there.
Scenario: `each-look-has-its-own-colours-and-shape`; unit `frameDocument.test.ts`; VAM unit `the_style_stays_small`. Status: met

**AL-R713** WHILE the look is Bold THE SYSTEM SHALL draw the menu and the title part beside or above it in the company colour, in light and in dark, through `--vam-menu` and `--vam-menu-text`. Its text is white or `#10151d`, white first, or the better of the two if neither reads. The colour shifts in steps of 2%, darker under white text and lighter under dark text, until all text in it is readable, also on the marked item. In this part buttons, links, counts and badges use the text colour and the menu colour only, and the brand lock holds these. In a widget, in high contrast on paper, and in an app without a menu there SHALL be no coloured part. An app without a menu still has Bold's colours, corners and shadow.
Scenario: `bold-has-a-menu-in-the-company-colour` (default, yellow, navy, red; each with the brand locked; at 1000 and 390 px); `text-is-easy-to-read-in-every-look`. Status: met

**AL-R714** WHEN a box or a question opens from the title part of a Bold app THE SYSTEM SHALL draw it in the normal colours of the set, so that Delete stays red and Cancel grey.
Scenario: `bold-has-a-menu-in-the-company-colour`. Status: met

**AL-R715** WHILE the saved motion is `calm` THE SYSTEM SHALL make the times of AL-R251 (hover, press, a box that opens) 1.5 times as long, with `--vam-motion`. WHILE it is `none`, they SHALL take no time, and an app SHALL open without its launch mark. A device set to less motion keeps its rule from AL2.
Scenario: `motion-can-be-calm-or-off`; unit `frameDocument.test.ts`. Status: met

### The logo in apps

**AL-R720** WHEN a logo is saved and an app opens in one of the places of AL-R120 (the app view, beside a chat, its own address, the pop-up of a card, History) THE SYSTEM SHALL show the logo at the top of the title part, 24 px high and at most 160 px wide, with an empty alternative text. In dark and on a coloured menu it stands on a small light panel. It SHALL still be there after the app draws new content, and on paper. A page without a title part, a card, a widget and a pinned app show none.
Scenario: `the-company-logo-is-at-the-top-of-an-app`; unit `frameDocument.test.ts`. Status: met

**AL-R721** WHEN an app stands under the label strip, which has the logo already (an app shared by someone else), THE SYSTEM SHALL NOT show it a second time.
Scenario: `the-company-logo-is-at-the-top-of-an-app`. Status: met

### When the look changes

**AL-R730** WHEN the saved theme changes while any page with the script is open, also a document or slides, THE SYSTEM SHALL keep that page exactly as it is: its look, typed text, open screen and place. This also covers apps that run on the dashboard, and new content, print and light or dark in that page use the theme it was built with. WHEN the page is opened again, or built again for any other reason (Reload, a new version), it SHALL use the newest theme.
Scenario: `an-open-app-keeps-its-look-until-it-is-opened-again` (app view and dashboard); unit `PageFrame.test.tsx`. Status: met

**AL-R731** WHEN the saved theme changes while a widget or card without the script shows THE SYSTEM SHALL draw it again with the new theme, at the moments the app reads the theme today (window focus, and after a save in this window).
Scenario: `widgets-take-the-new-look-right-away`; unit `PageFrame.test.tsx`. Status: met

### The Look screen

**AL-R740** WHEN an admin opens Organization settings THE SYSTEM SHALL show a section **Look** (`/org-settings/look`) with the choices on the left and the preview on the right, or below each other in a narrow window. WHEN the person isn't an admin, the section SHALL only say that an admin can change the look.
Scenario: `an-admin-gives-the-company-a-look` (at 1200 and 700 px), `only-an-admin-can-change-the-look`. Status: met

**AL-R741** THE SYSTEM SHALL offer these choices and show the saved ones first. The screen works with the keyboard and names each choice to a screen reader.

- **Look:** the five looks. With none saved, Clean is marked.
- **Colour:** a colour picker and a field for `#rrggbb`.
- **Logo:** upload, replace or remove (R744).
- **Font:** "The look's own", or one family for text and headings: Hanken Grotesk, Inter, Source Serif 4, Lora, IBM Plex Sans, or a font the company uploaded (R745). If the saved fonts are the look's own, "The look's own" is marked, also when that is one of the families. If they are another pair, such as one font for text and one for headings, an extra choice names both and keeps them.
- **Motion:** Normal, Calm, None.

Scenario: `an-admin-gives-the-company-a-look`. Status: met

**AL-R742** WHEN the admin picks another look THE SYSTEM SHALL also take its suggested colour, if the colour now is the suggested colour of the look before, and its own fonts, if the fonts now are the own fonts of the look before. Any other colour or font SHALL stay.
Scenario: `a-new-look-keeps-the-colour-you-chose`; unit of the form's rules. Status: met

**AL-R743** WHEN the colour is not a valid `#rrggbb` THE SYSTEM SHALL say so at the field, keep the last good colour in the preview, and hold Save back. With a valid colour it SHALL save as `brandText` the first of white, `#10151d` and black that reads at 4.5 to 1 on it. One of them always does, so VAM never refuses a colour.
Scenario: `an-admin-gives-the-company-a-look`; unit (4,096 colours). Status: met

**AL-R744** WHEN the admin picks a logo file (PNG, JPEG, WebP, GIF, AVIF or SVG) THE SYSTEM SHALL take it if it fits VAM's limit of 64 KiB as text (about 48 KB as a file). A bigger picture that isn't an SVG SHALL be made smaller, to a PNG 144 px high. If it still doesn't fit, can't be read or is another type, the screen SHALL say why and keep the logo from before.
Scenario: `a-logo-that-is-too-big-is-made-smaller` (also an SVG that is too big, a broken file and a PDF). Status: met

**AL-R745** WHEN the admin uploads a font file (WOFF2, up to 2 MiB) THE SYSTEM SHALL ask for its family name, weight and style (normal or italic), with a guess from the file name, and send it with the font route of today. The route's own `name` is made from the three, such as `acme-sans-700-normal`, with a number added if another family has it. So the same family, weight and style replaces the font from before, and the screen says so first. The font SHALL be in the list at once and in use only after Save. The screen SHALL show VAM's reason when it refuses a font (not a WOFF2, too big, the name of a built-in font, more than 24 fonts).
Scenario: `an-admin-uploads-a-company-font`; unit for the made name. Contract: `PUT /v1/node/theme/fonts/{name}`, unchanged. Status: met

**AL-R747** THE SYSTEM SHALL let a font upload work on web and in the desktop app. On web, `nginx.conf` allows 3 MB on the font route only (1 MB elsewhere, as today). The desktop app gets one command, `vamd_put_font`, which sends bytes up to 2 MiB and can reach only this route.
Scenario: unit for `nginx.conf`; Rust unit for the command (path and size). Status: met

**AL-R746** WHEN the admin deletes an uploaded font THE SYSTEM SHALL ask first, then delete it. WHEN the saved theme uses the font, VAM refuses (409) and the screen SHALL say to pick and save another font first. If it is the saved font for code, which this screen can't change, the screen SHALL show VAM's reason.
Scenario: `an-admin-uploads-a-company-font`. Contract: `DELETE /v1/node/theme/fonts/{name}`, unchanged. Status: met

**AL-R750** WHEN a choice changes THE SYSTEM SHALL show it in the preview without saving it. The preview shows one of the admin's own apps, the newest first, and a list to pick another. A light and dark switch beside it changes the preview only. The preview is a new way to build a page in `PageFrame`: like the app view, so with its menu, logo and Bold's colour, but without the script, and in a frame that takes no press and no focus. It shows the app's first screen and sends nothing.
Scenario: `the-preview-shows-your-own-app-and-sends-nothing` (menu and logo are there; a click on a button and on a tab changes nothing); unit `PageFrame.test.tsx`. Status: met

**AL-R751** WHEN the admin has no app, or the picked one can't be loaded, THE SYSTEM SHALL show a sample app that comes with the Squrell App, marked "Sample". It is loaded only on this screen. WHEN the picked app is written as plain HTML, a line SHALL say that looks don't change such an app.
Scenario: `the-preview-has-a-sample-app`; unit (the sample is VAM's golden page `app-menu`). Status: met

**AL-R760** WHEN the admin presses Save THE SYSTEM SHALL send every field that a `PUT` takes (not the font lists or the date that the answer also has), as it read them, with only the shown choices changed. After that it SHALL say that it is saved, that widgets change now, and that open apps change when they are opened again. Two admins who save one after the other: the last one wins, as today.
Scenario: `an-admin-gives-the-company-a-look`. Contract: `PUT /v1/node/theme`. Status: met

**AL-R761** WHEN a save fails THE SYSTEM SHALL show the reason and keep all choices in the form. WHEN the admin picks another section or closes the settings with unsaved choices, it SHALL ask first. Closing or reloading the window brings the browser's own question.
Scenario: `a-failed-save-keeps-the-choices`, `unsaved-choices-are-not-lost`. Status: met

**AL-R762** WHEN the admin presses **Back to the default** THE SYSTEM SHALL fill the form with Clean, its colour and fonts, no logo and normal motion, and show it in the preview. Nothing changes until Save. Save SHALL then put all saved colours, corners, spaces and fonts back to VAM's defaults, and keep the locks, language, currency and uploaded font files.
Scenario: `back-to-the-default-needs-a-save`. Status: met

### The shared files

**AL-R770** WHEN `blocks.css` changes for R712 to R714 THE SYSTEM SHALL keep within the limits of AL-R104, as AL3 changes them (AL-R350), and `card-small` within 8 KB. `base.css`, `runtime.js` and `bridge.schema.json` don't change.
Scenario: VAM unit `the_style_stays_small`; unit `specDigest.test.ts`. Status: met

## Measured for this spec

In Chromium, with the lane's real code and a trial patch of about 60 lines on `pageColours.ts` and `frameDocument.ts`. Files: project files, `app-look/al7/tests`.

- **Colours:** 4,096 company colours, five looks, four sets, no failure. Bold used the exact company colour in its menu for 2,500 of them, and a shifted shade for the others.
- **On the page:** the golden page `app-menu`, every screen, with buttons and an open question added to its title part. Five looks, four company colours (own, yellow, navy, red), brand locked, four sets. The lowest was 4.63 in normal and 7.07 in high contrast. Nothing scrolled sideways at 1000 px.
- **Two faults found and fixed in the trial:** a question opened from Bold's title part was all in the menu colour (R714). A widget in Bold had a white button on white, because the lock of the menu held there too (R713). The second round had no fault, also in Soft and Bold widgets with two colours.
- **Size:** `blocks.css` grows by 156 bytes, before it is made small. `card-small` should grow by about 16 bytes and has 67 left. The build must measure both.
- **Preview:** a page built without the script shows its first screen. Building one took 25 ms.
- **Not tried:** the logo by the real code (it was put in by hand for the picture), the Look screen, and uploads.

## Failures and limits

| What happens | What you see |
|---|---|
| The theme can't be read | VAM's default theme, as today. On the Look screen: an error with "Try again", and no form, so that a save can't wipe the theme |
| A dark logo with no background | It stands on a light panel in dark, so it stays visible. A white logo can't be seen in light. A second logo is tracked |
| A font file with many weights in one (variable) | It counts as the one weight you give it |
| An app is left open for days | It keeps its old look until it is opened again |
| A pinned data card | Its colours change at once. Its new line width comes at its next refresh, as in AL6 |
| The company saved its own backgrounds before | They stay until an admin saves a look. After that, only documents and plain HTML pages use them |

## Not proven by these tests

By hand before the release: font upload, colour picker, logo and preview in the Mac app; each look on a real iPhone; one real company logo in light, dark and Bold.

## Delivery

- **Waves:** 1. VAM's two fields, contract, SDK types and scenarios (R700 to R702). 2. The looks in the app and the lines in `blocks.css` (R710 to R715, R770). 3. Logo and open apps (R720 to R731). 4. The Look screen (R740 to R762). Waves 1 and 2 can run side by side. Wave 3 needs 2, and wave 4 needs all.
- **AL3 works on the same lane.** It also changes `blocks.css` and the golden pages, and brings boxes that can open from the title part. Wave 1 shares nothing with it. Wave 2 merges the lane first, makes the golden pages again and copies them to `e2e/fixtures/blocks/`. Whichever of the two comes second also runs `text-is-easy-to-read-in-every-look` with AL3's boxes in Bold.
- **Order of release:** the app first, then VAM, as for AL6.
- Tests that expect today's rebuild on a changed theme change with R730: two places in `e2e/page-apps.spec.ts` and three in `PageFrame.test.tsx`. They get another reason to rebuild.
- No CI on the lane. Each wave runs its own tests.
- **Notes in shipped specs**, one dated line each under "Spec changes", with the old text kept:

| Rule | Note |
|---|---|
| PP-R22, AL-R213 | A changed theme no longer rebuilds an open page with the script (R730) |
| PP-R24, PP-R26 | Two more fields in the theme, with their allowed words (R700 to R702) |
| PP-R42 | The logo is also in the app itself, and never twice (R720, R721) |
| PP-R75 | A tile is still drawn again at once (R731) |
| AL-R201 | New name `--vam-line` (R712). `--vam-menu`, `--vam-menu-text` and `--vam-motion` are set now (R713, R715) |
| AL-R601, AL-R602 | With a saved look, the light and dark sets come from its table (R710) |
| AL-R603 | In Bold's menu the lock holds the menu's text colour (R713) |

## Beyond the design

Approved by Roshan with this spec, 2026-12-28 09:43 IST, all as recommended. No route, table, permission, message or tool is new.

1. **Apps that run on the dashboard also keep their old look until the dashboard is opened again** (R730). The design says widgets change right away. Most do, but these can hold typed text. Approved: **yes**.
2. **The company logo at the top of every app** (R720, R721). The scope promises the logo in every app, but no piece draws it today. Approved: **yes**.
3. **Motion on the Look screen** (R741). The field is approved, but the design's list for the screen leaves it out. Approved: **yes**.
4. **A sample app in the preview** (R751), for an admin without an app. Approved: **yes**.
5. **Smaller rules.** `appAccents` and `ownThemes` come with AL8 and AL9. A saved look replaces a company's own backgrounds, text, lines, corners and state colours in apps (R710). Open documents and slides also keep the old theme until they are opened again (R730). The screen can delete a font (R746). Bold's menu may shift in shade (R713). Soft shows lines in widgets, high contrast and print (R712). Big logos are made smaller (R744). Back to the default needs a Save, and then also resets colours that were set without this screen (R762). One new style name, `--vam-line`. One new desktop command, and a higher upload limit on the web for the font route only (R745).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | AL-R700 (app-look), PP-R24, PP-R25, PP-R26 (page-protocol) | B | coordinator 2026-12-29 12:30Z | #634 | The theme has one more field, `appRules`. Left out of a `PUT`, it stays (FA-R200 to FA-R202) |
| 2026-12-29 | AL-R741, AL-R762 (VAM app-look) | B | coordinator 2026-12-29 12:30Z | Squrell-App #181 | The Look screen also has the rules for apps, and "Back to the default" leaves them (FA-R220, FA-R224) |
| 2026-12-29 | AL-R760 (VAM app-look) | B | coordinator 2026-12-29 12:30Z | Squrell-App #181 | A save leaves `appRules` out unless it was changed, and rules alone set no look (FA-R222) |
| 2026-12-28 | R714, R770 | A | build | this wave | Built sizes: every piece 23,265 of 24,576 bytes, `card-small` 8,141 of 8,192. |
| 2026-12-28 | R730 | A | build | this wave | An app that was opened while the theme couldn't be read keeps VAM's default theme until it is opened again too. To draw it again would take away what was typed. The logo in the line above a shared page belongs to the app around it, and changes at once. |
| 2026-12-28 | R740 | A | build | this wave | A member who opens the address of the screen sees the message with the normal menu at the side, not the settings' own. |
| 2026-12-28 | R745 | A | build | this wave | The app itself refuses a font over 2 MiB, with VAM's words. The same family, weight and style takes the name of the stored font, also when that name was made in another way. |
| 2026-12-28 | R750 | A | build | this wave | The preview's documents take each other's place, so they add no step to the browser's history. The preview changes 0.12 s after the last choice, because a colour picker sends many. |
| 2026-12-28 | R751 | A | build | this wave | If the list of the admin's apps can't be read, the sample is shown and a line says so. |
| 2026-12-28 | R760 | A | build | this wave | A choice made while a save runs stays as an unsaved choice. A font that is uploaded meanwhile changes only the list of fonts. With no look saved yet, Save is open at once, and the first save sets Clean. |
| 2026-12-28 | R761 | A | build | this wave | The settings have no close button: the ways out are another section, **Back to App**, a link, and the browser's Back and Forward. All of them ask. |
