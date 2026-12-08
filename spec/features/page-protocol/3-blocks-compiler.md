---
feature: page-protocol
code: BK
lane: feat/page-protocol
phase: 1c
title: Blocks compiler
status: approved
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/page-protocol.md on feat/page-protocol (sections 4.2b, 8 phase 3, 9 question 10); full grammar in project files rust-ui/research/blocks/grammar.md, reasons in rust-ui/research/blocks/report.md; https://claude.ai/artifact/KjXr2mSX9pQkEBcAa2793c
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations, and the Blocks research)
repos:
  - VAM           # vam-spec/src/blocks.rs, spec/page/blocks/ host templates and catalog, grammar trial results
  - Squrell-App   # one frame scenario with a rendered card; no new app code
new_routes: []    # no route in 1c; lane 2 wires page_publish and the page-version GET
changed_routes: []
depends_on_specs:
  - page-protocol-2-page-protocol.md (1b): `vam_page::clean`, `CleanPage`, the frame, base.css, theme variables, and the theme route (`GET /v1/node/theme`) that carries the `locale` and `currency` fields.
locked_decisions_relied_on:
  - Cards and app pages are written in Blocks (`page.blocks` + `page.json`); documents and decks stay HTML; both end as the same clean Page (Roshan, 8 Dec 07:36Z).
  - A Page has no model-written script and no network from the frame (design section 1).
  - No `$state`; totals come from the handler's snapshot (owner rule, design 4.2b).
  - Blocks is not Jig; Jig stays frozen; Blocks only copies its path style and tone names (design 4.2b, section 7).
  - Lane 2 owns `page_publish` and the page-version GET; both call this module (lane 2 design section 2).
  - Blocks pages are rendered on the server with the latest snapshot when lane 2's page-version GET is called; no new route (Blocks research 5.1, approved 09:05Z).
  - Optional `schema` field in `page.json`, inferred from `snapshot.json` when absent (research 5.2, approved).
  - Answers recommended in research section 6 (questions 1 to 9) and design question 10.
---

# 1c: Blocks compiler

Notes: line numbers are VAM `193165b`. No route reaches the module until lane 2 (spec 2a: `page_publish`
calls `check`; `GET /v1/pages/{id}` calls `render`), so most requirements are proven by unit tests.
Error codes are those of grammar.md section 15; component props are grammar.md section 8; every cap is
grammar.md section 12 (all caps below are stated there).

## Intent

vamd can check a short Blocks program (`blocks/1`) against the 29-component catalog, `page.json` and the
snapshot shape, returning errors made for one repair round, and render a checked program with a snapshot
into a clean Page from host templates and the org theme. A grammar trial runs first and gates the lock.

## Out of scope

- `$state`, `Each`, arithmetic, ternary, aggregates, indexing, rows inside rows (Later).
- Patch-by-name edits and `page_publish(patch:)`; edits use the existing `edit_file` (research 6.9).
- A `page_check` tool; `page_publish`, storing pages and the catalog digest, the page-version GET wiring (lane 2).
- Lane 4 action runtime: handlers, re-render after an action, form string conversion by manifest type.
- Phone table option `phone: "cards"`, more components, data-bound images (Later); any change to Jig.

## Requirements

Withdrawn: BK-R1, BK-R2, BK-R4, BK-R6, BK-R8, BK-R9, BK-R10, BK-R12, BK-R13, BK-R14, BK-R21, BK-R23, BK-R25, BK-R28

**BK-R29** WHEN the phase starts, before `blocks.rs` is written, THE SYSTEM SHALL have the 20 trial tasks (research `trial-prompts.md`) written in Blocks by at least 2 models, recording per task and model: pass on first try, pass after one round of fed-back errors, Blocks tokens against the same task in HTML, and a screenshot, in the results fixture `spec/page/blocks/grammar-trial.md`.
Proves: spec/page/blocks/grammar-trial.md (rerun: Sonnet and Haiku 40/40 first try; VAM PR 356)
Status: met (VAM PR 356)

**BK-R30** WHEN the trial results are in THE SYSTEM SHALL lock `blocks/1` only if at least 85% pass on the first try and at least 95% after one fed-back round; otherwise change names and argument style from the results and run the trial again.
Depends on: BK-R29. Proves: Unproven: results fixture shows the bar met; owner reads it before the lock
Status: met (VAM PR 356)

**BK-R31** WHEN `vam_spec::blocks::check(program, manifest, snapshot, opts)` is called THE SYSTEM SHALL return a checked program with its warnings, or the issues found.
Proves: Unproven: unit test vam-spec blocks check
Status: pending

**BK-R32** WHEN `vam_spec::blocks::render(checked, snapshot, theme, files)` is called THE SYSTEM SHALL return a `CleanPage` (format 1) built from that snapshot, where `theme` is a `blocks::Theme { locale, currency, now }` (vamd fills it from the node theme and its clock) and `files` is a read-only workspace file source given by the caller.
Proves: Unproven: unit test vam-spec blocks render
Status: pending

**BK-R26** WHEN `check` or `render` runs THE SYSTEM SHALL do no I/O of its own (files come only through the caller's file source, the time only from `theme.now`) and evaluate nothing as script.
Proves: Unproven: unit test vam-spec blocks pure
Status: pending

**BK-R3** WHEN a program is parsed THE SYSTEM SHALL accept only `name = Expr` statements and `#` comments, refusing any other line with `syntax`.
Proves: Unproven: unit test vam-spec blocks parse
Status: pending

**BK-R75** WHEN a program has no `root` statement THE SYSTEM SHALL refuse it with `no_root`.
Proves: Unproven: unit test vam-spec blocks parse
Status: pending

**BK-R33** WHEN `root` is not a `Page` call THE SYSTEM SHALL refuse it with `root_not_page`.
Proves: Unproven: unit test vam-spec blocks root
Status: pending

**BK-R34** WHEN a name is defined twice THE SYSTEM SHALL refuse the program with `duplicate_name`.
Proves: Unproven: unit test vam-spec blocks duplicate names
Status: pending

**BK-R7** WHEN names refer to each other in a cycle THE SYSTEM SHALL refuse the program with `cycle`.
Proves: Unproven: unit test vam-spec blocks cycles
Status: pending

**BK-R76** WHEN a name is used but never defined THE SYSTEM SHALL refuse the program with `unknown_ref`.
Proves: Unproven: unit test vam-spec blocks unknown refs
Status: pending

**BK-R35** WHEN a program breaks the lexical rules of grammar.md section 3 (single quotes, `;`, a missing comma, a bad escape, a name outside `[a-z][a-z0-9_]{0,39}`) THE SYSTEM SHALL refuse it at the first such error with a hint.
Proves: Unproven: unit test vam-spec blocks lexer
Status: pending

**BK-R36** WHEN a call passes positional arguments THE SYSTEM SHALL accept them only for that component's required props in their fixed order, and refuse a positional after a named argument (`positional_after_named`, `too_many_args`).
Proves: Unproven: unit test vam-spec blocks arguments
Status: pending

**BK-R37** WHEN a call names a component outside the 29 (Page, Section, Row, Column, Grid, Tabs, Tab, Heading, Text, Stat, Badge, Progress, KeyValue, Image, Link, Table, Col, List, BarChart, LineChart, PieChart, Form, Input, Number, Select, Date, Toggle, Button, Html) THE SYSTEM SHALL refuse it with `unknown_component` and the nearest name.
Proves: Unproven: unit test vam-spec blocks components
Status: pending

**BK-R11** WHEN a call has an unknown prop or a prop of the wrong type THE SYSTEM SHALL refuse it, never drop it.
Proves: Unproven: unit test vam-spec blocks props
Status: pending

**BK-R38** WHEN a component is placed where grammar.md section 8 forbids it (Tab outside Tabs, Col outside Table columns, a field outside a Form, Button or Form inside a Form, a Table, List or chart inside a row template) THE SYSTEM SHALL refuse it with `not_allowed_here`.
Proves: Unproven: unit test vam-spec blocks placement
Status: pending

**BK-R39** WHEN a value is parsed THE SYSTEM SHALL accept only literals, lists, maps, component calls, references, `data.`/`item.` paths, the six format calls and `"{...}"` interpolation, and refuse anything else.
Proves: Unproven: unit test vam-spec blocks values
Status: pending

**BK-R5** WHEN a program uses `$state` or any `$` name THE SYSTEM SHALL refuse it.
Proves: Unproven: unit test vam-spec blocks no state
Status: pending

**BK-R40** WHEN an operator, ternary or arithmetic appears outside `when:` THE SYSTEM SHALL refuse it with `operator_not_allowed` and the fix "put it in the snapshot".
Proves: Unproven: unit test vam-spec blocks operators
Status: pending

**BK-R41** WHEN a painted component's `when:` condition is false at render THE SYSTEM SHALL leave the component out.
Proves: Unproven: unit test vam-spec blocks when
Status: pending

**BK-R42** WHEN a `when:` comparison uses an ordering operator on a non-number, or sides of different known types, THE SYSTEM SHALL refuse it with `wrong_type`.
Proves: Unproven: unit test vam-spec blocks when types
Status: pending

**BK-R43** WHEN a format call (`money number percent date datetime ago`) is rendered THE SYSTEM SHALL format the value with the theme `locale` and `currency` (defaults `en`, `EUR`), a code in `money(v, "USD")` overriding the currency and `percent` reading a fraction; `date`, `datetime` and `ago` use UTC and `theme.now`.
Depends on: 1b theme route fields `locale`, `currency`. Proves: Unproven: unit test vam-spec blocks formats
Status: pending

**BK-R44** WHEN a string holds `{...}` THE SYSTEM SHALL allow only a path or a format call inside the braces and refuse anything else.
Proves: Unproven: unit test vam-spec blocks interpolation
Status: pending

**BK-R77** WHEN an interpolated value is rendered THE SYSTEM SHALL write it as escaped text.
Proves: Unproven: unit test vam-spec blocks interpolation
Status: pending

**BK-R78** WHEN a string holds `{{` or `}}` THE SYSTEM SHALL render each as a literal brace.
Proves: Unproven: unit test vam-spec blocks interpolation
Status: pending

**BK-R16** WHEN a string literal holds markup outside `Html(...)` THE SYSTEM SHALL write it as escaped text.
Proves: Unproven: unit test vam-spec blocks escaping
Status: pending

**BK-R45** WHEN a `tone` is a map such as `{paid: "success", _: "muted"}` THE SYSTEM SHALL pick the tone by the rendered value, `_` being the default.
Proves: Unproven: unit test vam-spec blocks tone maps
Status: pending

**BK-R46** WHEN a tone, size or gap is not one of its tokens (`tone`: neutral accent muted info success warning danger; `size`, `gap`: small medium large) THE SYSTEM SHALL refuse it with `bad_token` and the nearest token.
Proves: Unproven: unit test vam-spec blocks tokens
Status: pending

**BK-R47** WHEN a colour-like prop (`color`, `style`, `class`, width, font) is used THE SYSTEM SHALL refuse it with `unknown_prop` and a fix naming the token to use.
Proves: Unproven: unit test vam-spec blocks colour props
Status: pending

**BK-R48** WHEN `item` or `item.path` is used outside a Table's columns and actions, a List template or a chart's fields THE SYSTEM SHALL refuse it with `item_outside_rows`.
Proves: Unproven: unit test vam-spec blocks item scope
Status: pending

**BK-R49** WHEN a path indexes a list THE SYSTEM SHALL refuse it with `syntax` and the `[0]` hint.
Proves: Unproven: unit test vam-spec blocks no indexing
Status: pending

**BK-R79** WHEN a row template reads rows inside rows THE SYSTEM SHALL refuse it with `nested_rows`.
Proves: Unproven: unit test vam-spec blocks nested rows
Status: pending

**BK-R50** WHEN `page.json` has a `schema` THE SYSTEM SHALL check every `data.*` and `item.*` path against it, refusing a missing field with `bad_path`, the nearest name and the field list, and a list read as a value with `wrong_type`.
Proves: Unproven: unit test vam-spec blocks schema paths
Status: pending

**BK-R51** WHEN `page.json` has no `schema` and a `snapshot.json` is passed THE SYSTEM SHALL infer the shape from the snapshot and check paths against it.
Proves: Unproven: unit test vam-spec blocks inferred schema
Status: pending

**BK-R52** WHEN an app page has neither a `schema` nor a `snapshot.json` THE SYSTEM SHALL refuse it.
Proves: Unproven: unit test vam-spec blocks schema required
Status: pending

**BK-R80** WHEN a card has neither a `schema` nor a `snapshot.json` THE SYSTEM SHALL accept it with the warning `unchecked`.
Proves: Unproven: unit test vam-spec blocks schema required
Status: pending

**BK-R53** WHEN a card has no actions THE SYSTEM SHALL accept it without `page.json`, taking the format from the `.blocks` extension; a card with a Form or Button and no `page.json` SHALL be refused with `unknown_action`.
Proves: Unproven: unit test vam-spec blocks card manifest
Status: pending

**BK-R54** WHEN `page.json` is given THE SYSTEM SHALL require `format: "blocks/1"` and refuse any other or missing id with `unsupported_format`.
Proves: Unproven: unit test vam-spec blocks format id
Status: pending

**BK-R55** WHEN a Form or Button names an action that is in neither `page.json` `actions` nor `page.json` `effects` THE SYSTEM SHALL refuse it with `unknown_action` and the nearest name.
Note: `effects` are lane 6 outside-effect actions; until lane 6 ships, lane 4 refuses a non-empty `effects` map at publish, so here they are only further action names. BK-R56 to BK-R58 check fields against the named entry wherever it is.
Proves: Unproven: unit test vam-spec blocks action names
Status: pending

**BK-R56** WHEN a field or `values` key is not an input of its action, or is sent twice, THE SYSTEM SHALL refuse it (`field_not_in_action`, `duplicate_field`).
Proves: Unproven: unit test vam-spec blocks action fields
Status: pending

**BK-R57** WHEN a `required` action input is sent by no field or `values` entry THE SYSTEM SHALL refuse it with `missing_field` and the exact fix, for example `add values: {id: item.id}`.
Proves: Unproven: unit test vam-spec blocks missing field
Status: pending

**BK-R58** WHEN a field kind, a `values` literal or path, or a Select literal option does not match the input's type or `enum` THE SYSTEM SHALL refuse it with `field_type`.
Proves: Unproven: unit test vam-spec blocks field types
Status: pending

**BK-R22** WHEN a Form or Button has a valid action THE SYSTEM SHALL write `data-vam-action` on its form, with field names on the inputs and hidden inputs for `values`, as runtime 4.3 reads them.
Depends on: 1b runtime and bridge v1. Proves: Unproven: unit test vam-spec blocks action markup; a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: pending

**BK-R59** WHEN a Form or Button has `confirm:` THE SYSTEM SHALL render a two-step HTML popover (`popovertarget`) holding the real submit, adding no runtime attribute.
Proves: Unproven: unit test vam-spec blocks confirm popover; a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: pending

**BK-R17** WHEN a program has `Html(...)` THE SYSTEM SHALL pass its HTML and CSS through `vam_page::clean` and return its issues under that block's path.
Proves: Unproven: unit test vam-spec blocks html block
Status: pending

**BK-R60** WHEN an `Html` block is rendered THE SYSTEM SHALL insert it with no interpolation and refuse any `data-vam-action` inside it.
Proves: Unproven: unit test vam-spec blocks html static
Status: pending

**BK-R61** WHEN an `Html` block has CSS THE SYSTEM SHALL scope that CSS to the block with one wrapper class.
Proves: Unproven: unit test vam-spec blocks html scoped css
Status: pending

**BK-R62** WHEN `Html` text totals over 8 KiB in a card, or over 32 KiB in an app page (grammar.md section 12), THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks html cap
Status: pending

**BK-R63** WHEN an app page's `page.blocks` is over 64 KiB THE SYSTEM SHALL refuse it with `too_many` before parsing.
Proves: Unproven: unit test vam-spec blocks app caps
Status: pending

**BK-R81** WHEN an app page has over 400 statements THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks app caps
Status: pending

**BK-R82** WHEN an app page paints over 2 000 components (static count, references expanded) THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks app caps
Status: pending

**BK-R83** WHEN an app page or a card nests deeper than 16 THE SYSTEM SHALL refuse it with `too_deep`.
Proves: Unproven: unit test vam-spec blocks app caps
Status: pending

**BK-R64** WHEN a card's `page.blocks` is over 16 KiB THE SYSTEM SHALL refuse it with `too_many` before parsing.
Proves: Unproven: unit test vam-spec blocks card caps
Status: pending

**BK-R84** WHEN a card has over 80 statements THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks card caps
Status: pending

**BK-R85** WHEN a card paints over 400 components (static count, references expanded) THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks card caps
Status: pending

**BK-R65** WHEN one children list has over 60 items in an app page, or over 40 in a card, THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R86** WHEN one string is over 2 000 chars THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R87** WHEN a Table has over 12 columns THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R88** WHEN a Table has over 3 row actions THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R89** WHEN a Form has over 32 fields THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R90** WHEN a Tabs has over 8 tabs THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R91** WHEN a chart has over 6 series THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R92** WHEN `page.json` has over 32 actions for an app page, or over 8 for a card, THE SYSTEM SHALL refuse it with `too_many`.
Proves: Unproven: unit test vam-spec blocks item caps
Status: pending

**BK-R66** WHEN a Table or List is rendered THE SYSTEM SHALL paint at most `limit` rows (default 50, max 200) then "and N more".
Proves: Unproven: unit test vam-spec blocks row limit
Status: pending

**BK-R93** WHEN a chart is rendered with over 200 points THE SYSTEM SHALL draw the first 200, drop the rest and note it.
Proves: Unproven: unit test vam-spec blocks chart points
Status: pending

**BK-R67** WHEN a path is missing or null at render THE SYSTEM SHALL show `—`, and a missing list SHALL show the `empty` text.
Proves: Unproven: unit test vam-spec blocks nulls
Status: pending

**BK-R68** WHEN an issue is returned THE SYSTEM SHALL give `severity`, `code`, `path` (`JigError` style, `jig.rs:87`, positional props named), `line`, `col`, `message` and a concrete `fix`, as JSON and as the one-line text form of grammar.md section 15.
Proves: Unproven: unit test vam-spec blocks issue format
Status: pending

**BK-R69** WHEN a round has more than 20 issues THE SYSTEM SHALL return the first 20, errors before warnings and by line, and count the rest; warnings SHALL never block.
Proves: Unproven: unit test vam-spec blocks issue cap
Status: pending

**BK-R15** WHEN a program renders THE SYSTEM SHALL build the HTML only from host templates in `VAM/spec/page/blocks/` and style it only with `--vam-*` theme variables, `base.css` classes and the host CSS in `VAM/spec/page/blocks/`.
Proves: Unproven: unit test vam-spec blocks template allowlist
Status: pending

**BK-R70** WHEN a frame is under 520 px wide THE SYSTEM SHALL have the host CSS stack Rows, put Grids in one column (two for all-Stat grids) and scroll Tables sideways, by container queries.
Proves: Unproven: snapshot test vam-spec blocks host css; a-blocks-page-stacks-in-a-narrow-frame
Status: pending

**BK-R71** WHEN `Tabs` renders THE SYSTEM SHALL draw it as `:checked` radios with no script.
Proves: Unproven: unit test vam-spec blocks tabs; a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: pending

**BK-R19** WHEN `Image` names anything but a workspace file THE SYSTEM SHALL refuse it with `bad_asset`.
Proves: Unproven: unit test vam-spec blocks image
Status: pending

**BK-R94** WHEN `Image` names a workspace file THE SYSTEM SHALL list that file in the page's `assets`.
Proves: Unproven: unit test vam-spec blocks image assets
Status: pending

**BK-R72** WHEN `Link` has a URL other than `https:`, `http:`, `mailto:` or a path THE SYSTEM SHALL refuse it with `bad_url`.
Proves: Unproven: unit test vam-spec blocks link
Status: pending

**BK-R95** WHEN a valid `Link` is rendered THE SYSTEM SHALL write it as an anchor that the cleaner rewrites to `data-vam-href` (host confirm).
Proves: Unproven: unit test vam-spec blocks link markup
Status: pending

**BK-R20** WHEN a program has `BarChart`, `LineChart` or `PieChart` THE SYSTEM SHALL draw it on the server as inline SVG with no script and no outside `href`.
Note: the card fixture for this scenario contains a chart.
Proves: a-blocks-card-shows-in-the-locked-frame-with-the-org-theme
Status: pending

**BK-R18** WHEN render output is ready THE SYSTEM SHALL run `vam_page::clean` on it and return the cleaner's `CleanPage`.
Proves: Unproven: unit test vam-spec blocks output cleaned
Status: pending

**BK-R27** WHEN any accepted program's render output gets an error issue from `vam_page::clean` THE SYSTEM SHALL fail the test run.
Proves: Unproven: unit test vam-spec blocks output passes cleaner, over the 20 trial programs and generated programs
Status: pending

**BK-R73** WHEN `check` succeeds THE SYSTEM SHALL return `blocks::catalog_digest()` (SHA-256 of the catalog file, as `jig.rs:361`) with the checked program, for lane 2 to store per page version.
Proves: Unproven: unit test vam-spec blocks catalog digest
Status: pending

**BK-R74** WHEN the catalog changes within `blocks/1` THE SYSTEM SHALL fail a test if any component, prop, positional slot, default or token is removed, renamed or reordered (additive only).
Proves: Unproven: unit test vam-spec blocks catalog additive
Status: pending

**BK-R24** WHEN this phase lands THE SYSTEM SHALL leave the Jig catalog, IR and digest unchanged.
Proves: Unproven: existing unit tests vam-spec jig catalog digest; Squrell-App specDigest
Status: pending

## Scenarios to add (pending)

Squrell-App `e2e/page-frame.spec.ts`, Desktop Web, vamd mocked, page fixture made by `render` from a trial
card with a snapshot; the card contains a chart:
- `a-blocks-card-shows-in-the-locked-frame-with-the-org-theme`
- `a-blocks-page-stacks-in-a-narrow-frame` (BK-R70)
- `a-blocks-button-confirms-then-sends-its-action-from-the-frame` (BK-R22, BK-R59, BK-R71; the card has Tabs)

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | BK-R32, BK-R26, BK-R43 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | `render` takes a caller file source (Image assets, cleaner) and a `blocks::Theme { locale, currency, now }` (vam-spec cannot use the orchestrator's Theme); no I/O of its own; dates and `ago` in UTC from `theme.now`. |
| 2026-12-08 | BK-R15 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | Host CSS from `spec/page/blocks/` allowed alongside base.css (BK-R70 needs it). |
| 2026-12-08 | BK-R29, BK-R30 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | The 8 Dec trial run stays as history; the rerun after its fixes is the one the lock reads. Screenshots come with the renderer (W3); HTML token counts from one Sonnet HTML answer per task. |
| 2026-12-08 | BK-R22, BK-R59, BK-R70, BK-R71 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | Two scenarios added (playbook asks 3 to 8): narrow-frame stacking and a confirmed button action. |
