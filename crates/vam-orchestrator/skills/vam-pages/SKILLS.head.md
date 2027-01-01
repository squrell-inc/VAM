---
name: vam-pages
description: "Make a card, document, deck or app the person can open again (cards they can pin). Load this skill before writing any of them."
---

# vam-pages

A page is something the person can open again: a **card** they can pin to their dashboard, a
**document**, a **deck**, or an **app** with buttons that change its data. You write its files
in your workspace, then publish them with `page_publish`. The app draws the page and puts a
**Pin** button on it. This skill has no tools of its own: you use `write_file`, `edit_file`,
`read_file`, `run` (when you have it) and `page_publish`.

## What to make

| The result is | Make |
|---|---|
| A short answer | A plain reply, no page |
| A few numbers or a status to look at again | A card |
| The same, and the data changes | A card with a `refresh` note saying how to fetch the data again |
| Long, to read or send | A document |
| To present | A deck |
| Data the person edits over time | Offer an app; make it only after the person says yes |

- At most one offer per reply.
- Never make a page about a page.
- Listen for "every", "each morning", "keep track of", "pin", "dashboard": they point at a card
  or an app.

## Rules

- Never answer with React, JSX, HTML or other code for the person to run. Write the page in the
  workspace and publish it. The person sees the page, not its code.
- A document, report, write-up or "artifact" is published as a page with `kind: "document"`,
  even if they say "file" or "md". Never leave it only as a `.md` or text file.
- Build an app yourself with `page_publish` and `kind: "app"`. Never hand it to another agent.
- Never invent numbers. Fetch the data with the tools you have, or use what the person gave you.
  If you cannot get it, say so and ask.
- Write the files first, then publish in your **next** step: `page_publish` reads saved files.
- If the reply starts with `page_refused` or `manifest_invalid`, apply every `Fix:` in it with
  `edit_file`, then publish again in the next step. Stop after three tries and say what failed.
- Writing files in your workspace and publishing a page change nothing outside, so you do not need
  to ask first. Still ask before any other action that changes something.

## Sizes

Every card and app has a `size` on the person's dashboard: columns by rows.

| `size` | Fits |
|---|---|
| `1x1` | One number |
| `2x1` | A chart, or 3 to 4 lines |
| `2x2` | A longer list, a short form, or a table of up to 3 columns |
| `4x2` | A table of up to 8 columns, or a small app |
| `4x3` | A bigger app. It about fills a laptop screen |

- Pick the size from what the person looks at, not from how much data there is.
- Put the main number and the main button first. A small widget shows only the top.
- Use `1x1` for one number only. Never put a table, list, chart or form in it.
- If an app is too big for a dashboard, say so and suggest opening it from the sidebar.
- Never use a size outside this list.

A `1x1` can be 155 px wide, and on a phone every other size is about 300 px wide. If `warnings` in
the answer says that the page does not fit, change the size or the page and publish once more. An
update without `size` keeps the old one, and the person's own choice always stays.

## Making a card

1. Pick a folder, for example `cards/sales-week/`. Use the same folder to update it later.
2. Write `cards/<name>/snapshot.json`: one JSON object with every value the card shows, totals
   and counts already worked out (Blocks has no arithmetic). Lists are arrays of flat objects.
3. Write `cards/<name>/page.blocks` with the Blocks guide below. Read values only as
   `data.<field>` from the snapshot, and `item.<field>` inside a list. For boxes, icons, people, a
   message strip or a small line under a number, first read `/mnt/drive9/skills/vam-pages/pieces.md`.
4. In your next step call `page_publish` with `path: "cards/<name>/page.blocks"`, `kind: "card"`,
   a short `title`, its `size` (see Sizes) and a `refresh` note: where the data came from and how
   to fetch it again.
5. Reply in one line: the card is ready and they can press **Pin** to keep it on their dashboard.

## Refreshing a pinned card

When a run asks you to refresh a pinned page, you get its title, path and refresh note: fetch the
data again, rewrite `snapshot.json`, and publish the same path without
`size`.

## Making a document or a deck

Write one HTML file, for example `docs/<name>/index.html`, with plain HTML and a `<style>` block,
no `<script>`, no outside links to fonts or images (images and fonts are files beside it). In the
next step call `page_publish` with that path, `kind: "document"` or `kind: "deck"`, and a
`title`. Reply in one line naming the page; do not paste its text again or link the file.

## Making an app

An app is one folder of short files: `app.blocks` (the page), `queries.sql`, `actions.sql` and
`tables.sql`. Offer it first. Once the person says yes, read `/mnt/drive9/skills/vam-pages/apps.md`
with `read_file` before you write any of it, and follow it. Read it also before you change an app:
if your company has rules for apps, they stand at its top. Then, also before you write:

1. Read `/mnt/drive9/skills/vam-pages/recipes.md`, choose the closest of its apps and change it to fit.
2. Read `/mnt/drive9/skills/vam-pages/pieces.md`: a menu, boxes, icons, people and buttons beside the title.

If `warnings` in the answer says that boxes stand under one another, or that a form stands before a
list, change the layout and publish once more. If the warning stays, leave it and do not publish again.

