# Example: a CRM with screens (vam-pages)

People, a person, deals and a deal. Start from it when the app has records with pages of their own.
Read `apps.md` and `screens.md` first. What it shows:

- Menu screens (`people`, `deals`) give every value a default; a record's screen takes its `id`.
- `add_person` is in `logic/` to refuse a double and to open the new person with `app.go`.
- `-- moves:` holds the allowed steps of a deal, and `when:` shows only the buttons that are allowed.
- `look.json` gives the app its colour, `design/app.css` marks the deal cards (`design.md`).
- The free `offer_deal` can't close a deal. `win_deal` and `lose_deal` can't be undone: `:ask`.

Test it with `try_app`, `data: "sample"`, and read `screens`. A search is tried with a press of only
`at: {screen: "people", values: {q: "mira"}}`.

