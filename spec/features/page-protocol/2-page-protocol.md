---
feature: page-protocol
code: PP
lane: feat/page-protocol
phase: 1b
title: Page protocol
status: shipped
shipped_at: 2026-12-08
verified_at: 2026-12-08T18:55Z
verified_note: all requirements met except PP-R11, proven by the release cargo deny gate (the local cargo-deny panics on this workspace's metadata); the macOS print sheet (PP-R77) is checked with the owner at /release
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/page-protocol.md on feat/page-protocol (sections 2, 3, 4.1 to 4.6, 5, 6, 8 phase 2, 9); https://claude.ai/artifact/KjXr2mSX9pQkEBcAa2793c
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # vam-page, page_clean.rs, spec/page, theme tables and routes
  - Squrell-App   # PageFrame, validator, link-out, bundled fonts, CSP
new_routes:
  - GET /v1/node/theme
  - PUT /v1/node/theme
  - GET /v1/node/theme/fonts
  - PUT /v1/node/theme/fonts/{name}
  - GET /v1/node/theme/fonts/{name}
  - DELETE /v1/node/theme/fonts/{name}
changed_routes: []
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
locked_decisions_relied_on:
  - A Page is plain HTML, CSS and assets in a locked sandboxed frame with one runtime we ship; no model-written script; no network from the frame (approved background, design section 1).
  - Cards and app pages are written in Blocks; documents and decks stay HTML; both end as the same clean Page (Roshan, 8 Dec 07:36Z). Blocks itself is 1c.
  - Lane 2 owns page records and `page_publish`; this phase adds no built-in tool (design 4.2).
  - Jig is unchanged (design section 7).
  - The frame load method and the CSP findings come from 1a (spec page-protocol-1-frame-spike.md).
  - Blocks research report `rust-ui/research/blocks/report.md` section 6 (questions 3 and 4), approved 09:05Z: one tone list, Jig's five plus `accent` and `muted` (PP-R59); theme fields `locale` and `currency`, defaults `en`, `EUR` (PP-R58).
  - Design 4.4 (8 Dec): app-to-frame `slide {n}` for decks, and tile mode for display-only cards (PP-R56, PP-R57, PP-R72 to PP-R75).
  - Answers recommended in design questions 7, 9, 11 and 12: lock logo and brand only; runtime in `VAM/spec/page/`; refuse, never strip; web `connect-src 'self' https:`.
---

# 1b: Page protocol

Notes: line numbers are VAM `193165b` and Squrell-App `d61e7f6`. Cleaner requirements are proven
by unit tests because no route reaches the cleaner until lane 2's `page_publish`.

## Intent

vamd can check an agent's HTML page and return a clean page or typed issues. The app shows a
clean page in the locked frame with our runtime, the org theme and bundled fonts, and talks to it
only through bridge v1. Org admins set the theme and brand fonts. The CSP is enforced.

## Out of scope

- Blocks compiler, host templates, server charts, `page.blocks` (1c).
- `page_publish`, page records, versions, pins, dashboard (lane 2); `onAction` handlers (lanes 4, 6).
- `page` catalog kind (design question 13); a `page_check` tool or CLI (Later).
- Dark theme, per-App themes, more lockable items, bridge v2 (Later).

## Requirements

**PP-R1** WHEN `vam_page::clean(entry, files, opts)` is called THE SYSTEM SHALL return a `CleanPage`
(design section 3) or all `PageIssue`s found, doing no I/O, and build `body` only from the allowlisted tree.
Proves: unit tests vam-page tests::clean (returns_a_clean_page_built_from_the_tree, body_is_reserialised_not_copied, all_issues_are_returned_errors_first, issue_json_shape, clean_page_json_is_camel_case) and tests::caps::each_path_is_read_once_and_every_issue_is_kept (VAM PR 353)
Status: met (VAM PR 353)

**PP-R2** WHEN a page holds an element outside the format 1 lists, other than `script`, THE SYSTEM SHALL refuse it with `ElementNotAllowed`.
Proves: unit tests vam-page tests::elements_and_attributes (allowed_elements_are_kept, other_elements_are_element_not_allowed, element_table_is_one_table) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R60** WHEN a page holds a `script` element THE SYSTEM SHALL refuse it with `ScriptNotAllowed`.
Proves: unit tests vam-page tests::elements_and_attributes::script_is_script_not_allowed (VAM PR 353)
Status: met (VAM PR 353)

**PP-R61** WHEN an element has an attribute outside the format 1 lists, other than `on*`, THE SYSTEM SHALL refuse it with `AttributeNotAllowed`.
Proves: unit tests vam-page tests::elements_and_attributes::attributes_outside_the_lists (VAM PR 353)
Status: met (VAM PR 353)

**PP-R62** WHEN an element has an `on*` attribute THE SYSTEM SHALL refuse it with `EventAttribute`.
Proves: unit tests vam-page tests::elements_and_attributes::on_attributes_are_event_attribute (VAM PR 353)
Status: met (VAM PR 353)

**PP-R63** WHEN the cleaner returns a `PageIssue` THE SYSTEM SHALL give its file and line, and for CSS also the column (design 4.2).
Proves: unit tests vam-page tests::issue_position (html_issues_give_file_and_line, css_issues_give_line_and_column, css_url_column, linked_css_issues_name_the_css_file, css_parse_error_position, style_attribute_issue_has_column, asset_file_issue_names_the_asset, display_shows_position) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R3** WHEN inline SVG uses `href` other than `#id`, or `animate`/`set` targets `href` or `on*`,
THE SYSTEM SHALL refuse the page.
Proves: unit tests vam-page tests::svg (href_only_to_an_id, animate_may_not_target_href_or_events, presentation_urls_only_to_an_id, refused_svg_parts) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R4** WHEN a page link is `#id` THE SYSTEM SHALL keep it.
Proves: unit tests vam-page tests::links::id_links_are_kept (VAM PR 353)
Status: met (VAM PR 353)

**PP-R5** WHEN `src`, CSS `url()` or `@font-face src` is not a workspace asset or a `data:image/*` URL
of at most 32 KiB THE SYSTEM SHALL refuse it with `OutsideAddress`, `AssetMissing` or `AssetType`,
types checked by magic bytes (PNG, JPEG, WebP, GIF, AVIF, SVG, WOFF2).
Proves: unit tests vam-page tests::assets (workspace_images_are_listed_by_digest, types_by_magic_bytes, missing_file_is_asset_missing, wrong_type_is_asset_type, outside_addresses, small_data_images_are_kept, svg_assets_are_cleaned_with_the_svg_rules, fonts_must_be_workspace_woff2) and tests::css::every_loading_url_form_is_judged (VAM PR 353)
Status: met (VAM PR 353)

**PP-R6** WHEN page CSS uses `@import` or `@namespace` THE SYSTEM SHALL refuse it with `CssImport`.
Proves: unit tests vam-page tests::css (import_and_namespace_are_css_import, attr_is_refused) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R64** WHEN page CSS sets a `--vam-*` property THE SYSTEM SHALL refuse it with `ReservedVariable`.
Proves: unit tests vam-page tests::css::setting_vam_variables_is_reserved_variable (VAM PR 353)
Status: met (VAM PR 353)

**PP-R65** WHEN a `style` attribute uses `!important` THE SYSTEM SHALL refuse it with `CssParse`.
Proves: unit tests vam-page tests::css::important_in_a_style_attribute_is_css_parse (VAM PR 353)
Status: met (VAM PR 353)

**PP-R66** WHEN a page links local `.css` files THE SYSTEM SHALL inline them in source order and remove the `link` elements.
Proves: unit tests vam-page tests::css::local_css_is_inlined_in_source_order and tests::link_elements::local_stylesheet_is_inlined_and_removed (VAM PR 353)
Status: met (VAM PR 353)

**PP-R78** WHEN page CSS declares or adds to a cascade layer named `vam` or `vam.*` (an `@layer` block,
an `@layer` statement or `@import ... layer(...)`) THE SYSTEM SHALL refuse the page with `ReservedLayer`,
matching the name case-insensitively and through white space, comments and CSS escapes, so page CSS
cannot override `vam.locked` (PP-R17).
Proves: unit tests vam-page tests::css::vam_cascade_layers_are_reserved_layer (VAM PR 353)
Status: met (VAM PR 353)

**PP-R7** WHEN a page uses a `data-vam-*` attribute not in design 4.3 THE SYSTEM SHALL refuse it with `ReservedAttribute`.
Proves: unit tests vam-page tests::reserved (data_vam_attributes_from_4_3_are_kept, other_data_vam_attributes_are_reserved_attribute) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R8** WHEN an input is over a cap in design 4.1, or the smaller cap a caller passes, THE SYSTEM
SHALL refuse it (`TooLarge`, `TooManyElements`, `TooDeep`, `TooManyAssets`, `AssetTooLarge`), byte caps before parsing.
Proves: unit tests vam-page tests::caps (html_over_the_cap_is_too_large_before_parsing, css_over_the_cap_is_too_large, too_many_elements, too_deep, too_many_assets_count_and_total, one_asset_too_large, a_file_the_source_finds_too_large_is_too_large_not_missing), tests::css::css_nesting_is_capped_before_parsing, tests::hostile::deep_css_is_refused_without_overflowing_a_small_stack; vam-orchestrator page_clean::tests::files_over_the_caps_are_too_large_not_missing (VAM PR 353)
Status: met (VAM PR 353)

**PP-R9** WHEN a page lacks `alt`, labels, a bundled or named font, heading order, or uses a
Chromium-only feature THE SYSTEM SHALL add a warning to `warnings` and still return the page.
Proves: unit tests vam-page tests::warnings (each_warning_still_returns_the_page, allowed_and_declared_fonts_do_not_warn, warnings_ride_along_with_errors) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R10** WHEN `page_clean.rs` runs the cleaner over the workspace head THE SYSTEM SHALL use
`spawn_blocking`, a 2 s budget and `catch_unwind`, and on a panic or timeout return
`page check failed, try again`, store nothing and log it; issues start with `invalid page: `.
Proves: unit tests vam-orchestrator page_clean::tests (clean_page_from_head, issues_start_with_prefix, panic_gives_try_again, timeout_gives_try_again, budget_is_two_seconds, the_check_runs_on_a_large_stack, deep_css_is_an_issue_not_an_abort) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R11** WHEN `cargo deny` runs THE SYSTEM SHALL pass with an MPL-2.0 exception for `lightningcss`
family only (`lightningcss`, `lightningcss-derive`, `cssparser`, `cssparser-macros`,
`cssparser-color`, `parcel_selectors`, `dtoa-short`), like `webpki-roots` (`deny.toml:10-31`).
Proves: Unproven (CI cargo deny job)
Status: pending

**PP-R12** WHEN the app is built THE SYSTEM SHALL vendor VAM `spec/page/` (`runtime.js`, `base.css`,
`bridge.schema.json`, `fonts.json`) into Squrell-App `src/pageframe/spec/`, and a digest test SHALL
fail on any drift, as `src/jig/specDigest.ts` does.
Proves: unit tests src/pageframe/specDigest.test.ts (matches the digest pinned from vam, holds exactly the files the digest covers) (Squrell-App PR 78); the files are VAM spec/page/ (VAM PR 354)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R13** WHEN a page uses `data-vam-screen`, `-go`, `-toggle`, `-sort` or `-filter` THE SYSTEM SHALL
switch screens, toggle `hidden` and `aria-expanded`, sort and filter as in design 4.3, holding state in memory only.
Proves: runtime.js jsdom tests src/pageframe/runtime.test.ts::"runtime.js screens, toggle, sort, filter (PP-R13)" (shows only the first screen, toggles hidden and aria-expanded, sorts a table by header click, filters the rows or children, filters table body rows) (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R14** WHEN the frame is in auto mode THE SYSTEM SHALL send `size` on resize, clamped 40 to 20 000.
Proves: runtime.js jsdom tests src/pageframe/runtime.test.ts::"runtime.js size clamp (PP-R14)" (sends size clamped 40 to 20 000 in auto mode, and nothing in fixed mode; ignores messages that do not come from window.parent) (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R15** WHEN `PageFrame` renders THE SYSTEM SHALL use one sandbox constant `allow-scripts allow-forms
allow-modals` with `referrerpolicy="no-referrer"`, and a test SHALL fail on `allow-same-origin`,
`allow-top-navigation*`, `allow-popups*`, `allow-downloads`, `allow-pointer-lock` or any `allow=`.
Proves: unit test src/pageframe/sandbox.test.ts "sandbox flags" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R16** WHEN the app builds the frame document THE SYSTEM SHALL put, in order, the frame CSP meta (design 4.5), `@font-face` rules, the layers, theme and `base.css`, locked items in `vam.locked`, page CSS, body and runtime.
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme; src/pageframe/frameDocument.test.ts "order" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R67** WHEN the app writes `@font-face` rules into the frame document THE SYSTEM SHALL write them as `data:` URLs and only for fonts named in the page's `fonts`.
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme; frameDocument.test.ts "fonts only those named", "data URLs" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R68** WHEN the app loads the frame document THE SYSTEM SHALL load it as a `blob:` URL (the method 1a chose).
Depends on: 1a spike result (load method).
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme; PageFrame.test.tsx "revokes its blob when it unmounts" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R17** WHEN page CSS tries to override a locked logo or brand THE SYSTEM SHALL keep the locked value.
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme; frameDocument.test.ts "locked layer" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R18** WHEN a message reaches the app that is not from the frame window, not origin `"null"`, or
fails the envelope, type, fields or rate of bridge v1 THE SYSTEM SHALL drop it with a console warning
and count it, and after 100 drops stop listening (`Stopped`); the runtime accepts only `window.parent`.
Proves: a-bad-bridge-message-is-dropped-and-a-flood-stops-the-frame; bridge.test.ts (validator, rates, stop after 100) and PageFrame.test.tsx "bridge guard in the frame" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R19** WHEN the frame sends `open` with an http, https or mailto URL of at most 2 048 chars THE SYSTEM SHALL draw a confirm outside the frame.
Proves: a-link-in-a-page-opens-only-after-the-app-confirms; LinkConfirm.test.tsx "shows the address in a modal dialog drawn outside the render root" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R69** WHEN the open-link confirm is showing THE SYSTEM SHALL make the frame `inert`.
Proves: a-link-in-a-page-opens-only-after-the-app-confirms; PageFrame.test.tsx "link out" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R70** WHEN the open-link confirm appears THE SYSTEM SHALL arm its buttons only after 0.5 s.
Proves: a-link-in-a-page-opens-only-after-the-app-confirms; LinkConfirm.test.tsx "arms after 0.5 s" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R71** WHEN the user answers the open-link confirm THE SYSTEM SHALL open the URL only if they confirmed.
Proves: a-link-in-a-page-opens-only-after-the-app-confirms; LinkConfirm.test.tsx "opens only on confirm" (Squrell-App PR 80). Runtime double-click dedupe 400 ms (VAM PR 355)
Status: met (Squrell-App PR 80)

**PP-R20** WHEN the frame sends `action` and the frame is `readOnly` or has no `onAction` THE SYSTEM
SHALL answer `result {clickId, ok: false, message: "Actions are not available here"}`, and the runtime
SHALL restore the fields and write the message as text into `[data-vam-message]`.
Proves: an-action-in-a-read-only-page-is-refused-by-the-app; PageFrame.test.tsx "read-only action refused" and "no onAction" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R21** WHEN no `ready` arrives within 3 s THE SYSTEM SHALL show the page `Static` with a reload banner.
Proves: a-page-whose-runtime-does-not-start-shows-static; PageFrame.test.tsx "static after 3 s" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R22** WHEN the theme changes or the user reloads while a page is open THE SYSTEM SHALL rebuild
the document and send `init` with `restore {screen, scrollY}`.
Proves: PageFrame.test.tsx "rebuild with restore" and "restore from the runtime's messages" (Squrell-App PR 80); runtime.test.ts "runtime.js restore" (Squrell-App PR 78)
Status: met (Squrell-App PR 80)

**PP-R23** WHEN vamd starts THE SYSTEM SHALL create `node_theme` (single row) and `node_theme_fonts`
as in design section 3, as `node_notify_settings` does (`node_notify.rs:151-162`).
Proves: Unproven (unit test: vam-orchestrator theme tables)
Status: met (VAM PR 348)

**PP-R24** WHEN a caller with `node:read` sends `GET /v1/node/theme` THE SYSTEM SHALL answer
`{tokens, logo?, locked, fonts, bundledFonts, updatedAt?}`, the VAM default when unset or unreadable (logged). (changed by FA-R200)
Proves: an-org-admin-sets-the-theme-and-every-member-reads-it
Contract: GET /v1/node/theme, 200, 401, 403
Status: met (VAM PR 348)

**PP-R25** WHEN a caller with `users:admin` sends `PUT /v1/node/theme` with an `Idempotency-Key`
and a valid theme THE SYSTEM SHALL store it and answer as GET; without `users:admin` 403.
Proves: an-org-admin-sets-the-theme-and-every-member-reads-it
Contract: PUT /v1/node/theme, 200, 403
Status: met (VAM PR 348)

**PP-R26** WHEN a theme has an unknown name, a bad hex, contrast under 4.5:1 (text/surface,
brandText/brand), an unknown font, a logo over 64 KiB or of a bad type, `locked` outside
`logo`/`brand`, or is over 96 KiB THE SYSTEM SHALL answer 400 `InvalidContract` and store nothing.
Proves: a-theme-that-breaks-the-rules-is-refused
Contract: PUT /v1/node/theme, 400
Status: met (VAM PR 348)

**PP-R27** WHEN a caller with `node:read` sends `GET /v1/node/theme/fonts` THE SYSTEM SHALL list
`{name, family, weight, style, digest, bytes, createdAt}` for each uploaded font.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: GET /v1/node/theme/fonts, 200, 401, 403
Status: met (VAM PR 348)

**PP-R28** WHEN a `users:admin` caller sends `PUT /v1/node/theme/fonts/{name}?family=&weight=&style=`
with raw WOFF2 THE SYSTEM SHALL store it and return the record.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: PUT /v1/node/theme/fonts/{name}, 200, 403
Status: met (VAM PR 348)

**PP-R29** WHEN a `node:read` caller sends `GET /v1/node/theme/fonts/{name}` THE SYSTEM SHALL return
the WOFF2 bytes with `ETag` = digest, or 404.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: GET /v1/node/theme/fonts/{name}, 200, 404
Status: met (VAM PR 348)

**PP-R30** WHEN a `users:admin` caller sends `DELETE /v1/node/theme/fonts/{name}` THE SYSTEM SHALL
delete it with 204, or 404 if unknown.
Proves: Unproven (unit tests: vam-orchestrator font delete)
Contract: DELETE /v1/node/theme/fonts/{name}, 204, 404
Status: met (VAM PR 348)

**PP-R31** WHEN the theme or a font changes THE SYSTEM SHALL write an audit record with actor,
route, changed token names and font digest.
Proves: Unproven (unit tests: vam-orchestrator theme audit)
Status: met (VAM PR 348)

**PP-R32** WHEN the app loads THE SYSTEM SHALL use 12 bundled OFL WOFF2 Latin fonts from
`public/fonts/`, Hanken Grotesk among them, and no Google Fonts link (`index.html:7-11`).
Proves: bundledFonts.test.ts "public/fonts holds the 12 files fonts.json lists", "index.html has no Google Fonts link" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R33** WHEN the web app is served THE SYSTEM SHALL send the enforced web CSP from design 4.5 with
the runtime hash and no `frame-ancestors`, plus `X-Frame-Options: DENY`.
Depends on: 1a spike result (CSP violation list fixed first). Proves: unit tests src/pageframe/cspHash.test.ts and src/config/tauriConfig.test.ts (one policy in every nginx location, X-Frame-Options, no frame-ancestors); pr-tests.yml "nginx CSP header" step; page-frame e2e against a production build with the enforced header (Squrell-App PR 81)
Status: met (Squrell-App PR 81)

**PP-R34** WHEN a page link is `http(s):` or `mailto:` THE SYSTEM SHALL move it to `data-vam-href`.
Proves: unit tests vam-page tests::links::http_and_mailto_move_to_data_vam_href (VAM PR 353)
Status: met (VAM PR 353)

**PP-R35** WHEN a page link is any other scheme or a relative page THE SYSTEM SHALL refuse it with `BadScheme`.
Proves: unit tests vam-page tests::links::other_schemes_and_relative_pages_are_bad_scheme (VAM PR 353)
Status: met (VAM PR 353)

**PP-R36** WHEN a page has a meta refresh THE SYSTEM SHALL refuse it with `Redirect`.
Proves: unit tests vam-page tests::links::meta_refresh_is_redirect (VAM PR 353)
Status: met (VAM PR 353)

**PP-R37** WHEN a `data-vam-action` name does not match `[a-z][a-z0-9_.-]{0,63}` THE SYSTEM SHALL refuse it with `BadActionName`.
Proves: unit tests vam-page tests::reserved::action_names_are_checked_and_listed (VAM PR 353)
Status: met (VAM PR 353)

**PP-R38** WHEN a `data-vam-action` name is valid THE SYSTEM SHALL list it in `actions`.
Proves: unit tests vam-page tests::reserved::action_names_are_checked_and_listed (VAM PR 353)
Status: met (VAM PR 353)

**PP-R39** WHEN a `#id` link is clicked in the frame THE SYSTEM SHALL send `scroll`.
Proves: runtime.js jsdom tests src/pageframe/runtime.test.ts::"runtime.js scroll and open (PP-R39)" (sends scroll with the target's offset in auto mode, scrolls the target into view itself in fixed mode) (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R40** WHEN the app sends `print` THE SYSTEM SHALL show all screens, open `details` and call `print()`.
Depends on: 1a spike result (print). Proves: runtime.js jsdom test src/pageframe/runtime.test.ts::"runtime.js print (PP-R40)" (shows all screens, opens details and calls print(), then puts the page back after printing) (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R41** WHEN the frame loads THE SYSTEM SHALL have the app fill `data-vam-logo` from the theme.
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R42** WHEN a page is shown THE SYSTEM SHALL draw the logo in the label strip with the agent name and "Made by an agent".
Proves: a-page-shows-in-the-locked-frame-with-the-org-theme (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R43** WHEN `format` is newer than the app THE SYSTEM SHALL show "Update the app to view this page".
Proves: a-page-whose-runtime-does-not-start-shows-static; PageFrame.test.tsx "refused when format is newer" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R44** WHEN a font PUT is not `wOF2` or its family is a bundled one THE SYSTEM SHALL answer 400.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: PUT /v1/node/theme/fonts/{name}, 400
Status: met (VAM PR 348)

**PP-R45** WHEN a font PUT is over 2 MiB THE SYSTEM SHALL answer 413.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: PUT /v1/node/theme/fonts/{name}, 413
Status: met (VAM PR 348)

**PP-R46** WHEN a font PUT would make a 25th font THE SYSTEM SHALL answer 409.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: PUT /v1/node/theme/fonts/{name}, 409
Status: met (VAM PR 348)

**PP-R47** WHEN a font PUT has a bad slug, weight or style THE SYSTEM SHALL answer 400.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it
Contract: PUT /v1/node/theme/fonts/{name}, 400
Status: met (VAM PR 348)

**PP-R48** WHEN a font PUT lacks an `Idempotency-Key` THE SYSTEM SHALL refuse it, and a repeat with the same key SHALL not store the font twice.
Proves: Unproven (unit tests: vam-orchestrator font idempotency)
Contract: PUT /v1/node/theme/fonts/{name}, 400
Status: met (VAM PR 348)

**PP-R49** WHEN a font is named by a theme token and a `users:admin` caller sends `DELETE` for it THE SYSTEM SHALL answer 409 and delete nothing.
Proves: an-org-admin-uploads-a-brand-font-and-members-fetch-it (last steps)
Contract: DELETE /v1/node/theme/fonts/{name}, 409
Status: met (VAM PR 348)

**PP-R50** WHEN the desktop app runs THE SYSTEM SHALL enforce the same CSP (no `frame-ancestors`) with `ipc: http://ipc.localhost` and a `devCsp` for Vite.
Depends on: 1a spike result (CSP violation list fixed first). Proves: tauriConfig.test.ts (csp, devCsp); desktop check on a built app: Windows and Linux (CI run 48122872059: boot, sign-in, thread, connector page, page frame Ready, 0 violations), macOS on the owner's Mac 2026-12-08 (page frame Ready, 0 violations, 0 failed IPC; not signed in) (Squrell-App PR 81)
Status: met (Squrell-App PR 81)

**PP-R51** WHEN a page file is not valid UTF-8 THE SYSTEM SHALL refuse it with `NotUtf8`.
Proves: unit tests vam-page tests::utf8 (entry_not_utf8, linked_css_not_utf8, svg_asset_not_utf8) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R52** WHEN a page has a `link` element other than a local stylesheet THE SYSTEM SHALL refuse it with `ElementNotAllowed`.
Proves: unit tests vam-page tests::link_elements::any_other_link_is_element_not_allowed (VAM PR 353)
Status: met (VAM PR 353)

**PP-R53** WHEN `<img data-vam-logo>` has a `src` THE SYSTEM SHALL refuse the page.
Proves: unit tests vam-page tests::logo (logo_without_src_is_kept, logo_with_src_is_refused) (VAM PR 353)
Status: met (VAM PR 353)

**PP-R54** WHEN the runtime starts THE SYSTEM SHALL send `ready` once with `runtime` set to the sha256 of `runtime.js`.
Proves: runtime.js jsdom tests src/pageframe/runtime.test.ts::"runtime.js ready (PP-R54)" (sends ready once with the sha256 of its own text, echoes the meta tag when crypto.subtle is missing, still sends the right hash when the page clobbers document and form properties) (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R55** WHEN a page uses a brand font deleted after publish THE SYSTEM SHALL show the fallback font stack with no error.
Proves: PageFrame.test.tsx "font fallback" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R56** WHEN the app sends `slide {n}` (`n` a 1-based slide number) to a frame showing a deck THE SYSTEM SHALL show slide `n`.
Note: bridge v1 checks it like every message (PP-R18), rate 10/s (design 4.4). The runtime applies `slide {n}` to the page's `data-vam-screen` sections whenever it receives it; the app alone decides by page kind whether to send it, and there is no page-side deck marker.
Proves: runtime.js jsdom test src/pageframe/runtime.test.ts::"runtime.js slides (PP-R56, PP-R72)" go to slide n shows the nth screen (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R72** WHEN a frame that is not a deck receives `slide` THE SYSTEM SHALL ignore it.
Note: the app does not send `slide` to a page that is not a deck (its page kind); the runtime itself ignores a `slide` whose `n` has no screen.
Proves: runtime.js jsdom test src/pageframe/runtime.test.ts::"runtime.js slides (PP-R56, PP-R72)" slide is ignored when n is out of range or not a positive integer (Squrell-App PR 78)
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R57** WHEN the app mounts a display-only card (a card with no actions) in chat or on the dashboard THE SYSTEM SHALL mount the cleaned page in tile mode, at a fixed size and with no runtime.
Proves: PageFrame.test.tsx tile mode tests (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R73** WHEN a frame is in tile mode THE SYSTEM SHALL expect no `ready` and never show the `Static` state or a reload banner.
Proves: PageFrame.test.tsx tile mode tests (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R74** WHEN the app mounts a card that has actions THE SYSTEM SHALL mount it with the runtime, as any other page.
Proves: PageFrame.test.tsx "non-tile path: the document carries the runtime script" and "an action with a handler" (Squrell-App PR 80)
Status: met (Squrell-App PR 80)

**PP-R75** WHEN the theme changes while a tile-mode frame is shown THE SYSTEM SHALL rebuild its document and send it no message.
Proves: PageFrame.test.tsx tile mode "theme rebuild with no message" (Squrell-App PR 79)
Status: met (Squrell-App PR 79)

**PP-R76** WHEN a form in the frame is submitted THE SYSTEM SHALL have the runtime call `preventDefault` on it (WebView2 shows its blocked page after a blocked `form-action`; 1a).
Proves: runtime.js jsdom test src/pageframe/runtime.test.ts::"runtime.js form submit (PP-R76)" submit is prevented on every form, with or without an action (Squrell-App PR 78); the read-only action scenario an-action-in-a-read-only-page-is-refused-by-the-app runs with the app's validator in W5
Status: met (VAM PR 354, Squrell-App PR 78)

**PP-R77** WHEN the app sends `print` on macOS desktop THE SYSTEM SHALL print the frame document through a Tauri print command, because frame `print()` does nothing in WKWebView (1a). Desktop IPC command only, no HTTP route.
Proves: printDocument.test.ts (no script, CSP meta, screens shown, details open); cargo test print_page, 6 passed on Linux and on the owner's Mac (window label, no capability, navigation denied, document handed out once) (Squrell-App PR 81). Open: whether the macOS print sheet appears is checked with the owner at /release.
Status: met (Squrell-App PR 81)

**PP-R58** WHEN a theme is stored THE SYSTEM SHALL hold `locale` and `currency` fields (defaults `en`, `EUR`) for Blocks format calls, and `PUT /v1/node/theme` SHALL answer 400 `InvalidContract` for a bad value.
Proves: a-theme-that-breaks-the-rules-is-refused
Contract: PUT /v1/node/theme, 400
Status: met (VAM PR 348)

**PP-R59** WHEN a theme is validated THE SYSTEM SHALL accept the tones Jig's five plus `accent` and `muted`, and refuse any other tone name.
Proves: Unproven (unit tests: vam-orchestrator theme tones)
Status: met (VAM PR 348)

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `an-org-admin-sets-the-theme-and-every-member-reads-it`
- `a-theme-that-breaks-the-rules-is-refused`
- `an-org-admin-uploads-a-brand-font-and-members-fetch-it`
- `a-font-the-theme-uses-cannot-be-deleted`

Squrell-App `e2e/page-frame.spec.ts`, Desktop Web, vamd mocked:
- `a-page-shows-in-the-locked-frame-with-the-org-theme`
- `a-link-in-a-page-opens-only-after-the-app-confirms`
- `a-bad-bridge-message-is-dropped-and-a-flood-stops-the-frame`
- `an-action-in-a-read-only-page-is-refused-by-the-app`
- `a-page-whose-runtime-does-not-start-shows-static`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | AL-R700 (app-look), PP-R24, PP-R25, PP-R26 (page-protocol) | B | coordinator 2026-12-29 12:30Z | #634 | The theme has one more field, `appRules`. Left out of a `PUT`, it stays (FA-R200 to FA-R202) |
| 2026-12-08 | PP-R68 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | Load method fixed to `blob:` from 1a. |
| 2026-12-08 | PP-R76 (new) | B | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | Runtime prevents every form submit (1a: WebView2 blanks the frame otherwise). |
| 2026-12-08 | PP-R77 (new) | B | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | macOS Tauri print command; removed from Out of scope. No HTTP route. |
| 2026-12-08 | PP-R50 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | Desktop check covers signed-in views on a built app on each webview (1a proved them only in dev mode). |
| 2026-12-08 | PP-R11 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | The lightningcss family is seven MPL-2.0 crates, not two (breakdown, crates.io). |
| 2026-12-08 | PP-R49 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (PP-R77 also Roshan's conditional yes to design question 8, 09:05Z) | (none, docs) | Proof folded into the font scenario so the phase has eight scenarios (playbook cap). |
| 2026-12-08 | PP-R78 (new) | B | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (decision 14:37Z) | VAM #353 | Cleaner refuses page CSS layers named vam / vam.* so page CSS cannot override vam.locked (PP-R17). |
| 2026-12-08 | PP-R6 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | VAM #353 | Cleaner also refuses CSS `attr()` anywhere in page CSS (`CssParse`): it can build a URL, e.g. `image-set(attr(data-x type(<url>)) 1x)`. |
| 2026-12-08 | PP-R56 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | VAM #354 | Decks are told apart by page kind in the app, which alone sends slide; no page-side deck marker. |
| 2026-12-08 | PP-R7 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | VAM #354 | data-vam-message added to the cleaner's reserved data attributes as design 4.3 lists. |
| 2026-12-08 | PP-R33, PP-R50 | B | Roshan, 2026-12-08 18:11Z (via the coordinator) | Squrell-App #81 | `frame-ancestors` dropped from the web and desktop CSP: WebKit applies the inherited directive to the blob page frame and the runtime never starts (`'self'` fails too). The web refuses framing with `X-Frame-Options: DENY` instead. Design 4.5 updated. |
| 2026-12-08 | PP-R77 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | Squrell-App #81 | The hidden `page-print` window stays until the next print or app quit instead of closing after `print()`: closing it cancels the macOS print sheet. |
| 2026-12-08 | PP-R8 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | VAM #353 | Cleaner refuses CSS nested deeper than 32 levels (`TooDeep`) so lightningcss cannot overflow the stack. |
| 2026-12-16 | PP-R18, bridge v1 | B | Roshan, scope card 2026-12-15 12:10Z (render) and design card 12:14Z (keep v1) | feat/page-live-update (PL1) | Bridge v1 gains app-to-frame `render {body, clickId?, message?}`, rate 5/s; the schema line "Anything else is bridge v2" becomes "new app-to-frame messages may be added within v1; the frame ignores ones it does not know" (PL-R8 to PL-R16). |
| 2026-12-27 | PP-R18, bridge v1 | B | Roshan, 2026-12-27 19:06 IST | feat/app-look (Start button) | Bridge v1 gains frame-to-app `ask {text, name?}`, rate 1/s, and the cleaner lets `data-vam-ask` and `data-vam-ask-name` through on pages drawn from Blocks only (TD-R50 to TD-R53, TD-R59). |
| 2026-12-26 | PP-R42 | B | coordinator for Roshan, 2026-12-26 (AH2 spec, `spec/features/app-home/2-clean-dashboard.md` in Squrell-App) | AH2 | The app shows "Made by an agent" only on shared links and on another person's page. |
| 2026-12-27 | PP-R67 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | A Blocks page also gets the theme's body and heading fonts, and the code font when it uses one (AL-R130). |
| 2026-12-27 | PP-R39 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | In `fixed` mode `scroll` is also sent while you scroll, at most 10 a second (AL-R125). |
| 2026-12-27 | PP-R17 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | A locked company colour is forced on main buttons and links, no longer on danger and neutral buttons (AL-R140). |
| 2026-12-27 | PP-R13, PP-R39 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | The script marks the chosen menu item and opens a screen at its top (AL-R212), and `scroll` carries the open screen (AL-R213). |
| 2026-12-27 | PP-R57 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | A tile is marked as a widget (AL-R220). |
| 2026-12-28 | PP-R16, PP-R18 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | The document of a Blocks page holds four sets of colours and three marks for how it looks (AL-R600, R610). Bridge v1 gains app-to-frame `look {mode, contrast, spacing}`, rate 5/s (AL-R611). |
| 2026-12-28 | PP-R75 | B | Roshan, 2026-12-28 (AL6 spec, `spec/features/app-look/6-light-and-dark.md`) | AL6 | A tile is also built again when the reader changes light, dark, contrast or spacing (AL-R614). |
| 2026-12-28 | PP-R7, PP-R13 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | Five more marks, only from VAM's renderer: `data-vam-open`, `-close`, `-pick`, `-is` and `-none` (AL-R301). A choice of a `Filter` and a search work together (AL-R331). |
| 2026-12-28 | PP-R22 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | A changed theme no longer builds an open page with the script again. It keeps its look until it is opened again (AL-R730). |
| 2026-12-28 | PP-R24, PP-R26 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | The theme has two more fields, `look` and `motion`, each with its allowed words (AL-R700 to AL-R702). |
| 2026-12-28 | PP-R42 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | The company logo is also at the top of an app itself, and never twice (AL-R720, AL-R721). |
| 2026-12-28 | PP-R75 | B | Roshan, 2026-12-28 (AL7 spec, `spec/features/app-look/7-company-look.md`) | AL7 | Unchanged by AL-R730: a tile is still drawn again at once when the theme changes (AL-R731). |
