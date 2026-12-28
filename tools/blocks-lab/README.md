# Blocks lab

A page on your own computer to try how apps look. It draws Blocks with VAM's own code, in the same locked frame as the Squrell App.

Run `./start.sh`, then open http://localhost:4810. It needs Rust, Node 20 or newer and `python3`.

| Column | What it is | Files |
|---|---|---|
| Blocks | What VAM draws today | `page.blocks` |
| Blocks + design | The same `page.blocks`, with one house design for all apps and a small design for this app. **A trial, not in VAM** | `house.css`, `design.css`, `look.json` |
| Free HTML | The agent's own HTML and CSS, with data filled in. **A trial, not in VAM** | `free.html` |

- Buttons work. Each column has its own copy of the data, in memory. "Reset data" starts again.
- Save a file, here or in an editor, and the page draws again.
- To add an app, copy a folder in `apps/`.
- `rules.mjs` holds the design rules. A `design.css` that breaks one is not used, and the page says what to write instead.
- `handler.py` runs on your computer without VAM's locks. Read one before you add it.
- `public/frame.js` is generated from the Squrell App and is not updated by itself. Fonts are the system's.
