# Blocks grammar trial: results (rerun, 8 Dec 2026)

BK-R29, BK-R30. This rerun is the one the `blocks/1` lock reads; the first run (below) is history.

**Setup.** Two models, Claude Sonnet 5.5 and Claude Haiku 5.5, each given only `reference.md` (this folder,
with the first run's fixes) and the 20 tasks (`trial/`, prompts in the research `trial-prompts.md`), blind:
no checker, no other files, one answer per task. Answers checked with `proto/blocks_check.py` against each
task's `schema.json` and `page.json`. A repair round was ready but not needed. Sonnet also wrote each task
as plain HTML + CSS (no script) for the size comparison. Answers: `trial-out/<model>/`.

**Token counts.** The o200k BPE file could not be downloaded here (blocked by the network proxy), so sizes
are estimates: characters / 4. The Blocks-to-HTML ratio is what matters; exact o200k counts can be filled
in later with `tokens/measure.py` where the file is available.

| Task | Kind | Sonnet first try | Sonnet after 1 round | Haiku first try | Haiku after 1 round | Sonnet Blocks tokens (est.) | Haiku Blocks tokens (est.) | HTML tokens (est., Sonnet) | Screenshot |
|---|---|---|---|---|---|---|---|---|---|
| A01 | app | yes | yes | yes | yes | 205 | 211 | 607 | W3 |
| A02 | app | yes | yes | yes | yes | 183 | 186 | 528 | W3 |
| A03 | app | yes | yes | yes | yes | 189 | 183 | 475 | W3 |
| A04 | app | yes | yes | yes | yes | 209 | 210 | 440 | W3 |
| A05 | app | yes | yes | yes | yes | 196 | 185 | 451 | W3 |
| A06 | app | yes | yes | yes | yes | 199 | 210 | 653 | W3 |
| A07 | app | yes | yes | yes | yes | 170 | 168 | 405 | W3 |
| A08 | app | yes | yes | yes | yes | 234 | 224 | 672 | W3 |
| C01 | card | yes | yes | yes | yes | 86 | 89 | 182 | W3 |
| C02 | card | yes | yes | yes | yes | 68 | 80 | 197 | W3 |
| C03 | card | yes | yes | yes | yes | 70 | 70 | 388 | W3 |
| C04 | card | yes | yes | yes | yes | 114 | 107 | 459 | W3 |
| C05 | card | yes | yes | yes | yes | 80 | 66 | 214 | W3 |
| C06 | card | yes | yes | yes | yes | 53 | 52 | 348 | W3 |
| C07 | card | yes | yes | yes | yes | 91 | 90 | 368 | W3 |
| C08 | card | yes | yes | yes | yes | 118 | 107 | 300 | W3 |
| C09 | card | yes | yes | yes | yes | 78 | 79 | 266 | W3 |
| C10 | card | yes | yes | yes | yes | 75 | 81 | 272 | W3 |
| C11 | card | yes | yes | yes | yes | 74 | 90 | 284 | W3 |
| C12 | card | yes | yes | yes | yes | 144 | 112 | 366 | W3 |

## Totals against the bar (BK-R30: at least 85% first try, at least 95% after one round)

| Model | First try | After one round | Blocks tokens (est., all 20) |
|---|---|---|---|
| Sonnet | 20/20 | 20/20 | 2636 |
| Haiku | 20/20 | 20/20 | 2600 |
| Both | **40/40 (100%)** | **40/40 (100%)** | |

HTML for the same 20 tasks (Sonnet): 7875 tokens (est.), so Blocks is about 3.0x smaller.

**Lock: Bar met: lock blocks/1.**

## First run (history, 8 Dec 2026, before the reference fixes)

Sonnet 15/20 first try, Haiku 19/20, both 20/20 after one repair round (34/40 = 85%, 40/40). All five Sonnet
failures were chart fields written as field-name strings, and Haiku made one invented field. The fixes now in
`reference.md`: chart fields accept a field-name string (as `Col`) with one chart example; Select options from
`{value, label}` rows; `percent()` reads a fraction; Stat takes one tone string; `{path}` in Page, Section and
Heading titles; Progress `max:` takes a number or `data.x`; `when:` inside List templates and Table columns.
Full first-run table: research `trial-results.md`.
