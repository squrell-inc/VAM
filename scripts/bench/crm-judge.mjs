// Judges a CRM that a model built from one message (full-apps FA-R429), for the scenario
// `a-model-builds-a-crm-from-one-message`. Node without packages; run it through the runner:
//   scripts/e2e/run.sh --bench --mock --scenarios a-model-builds-a-crm-from-one-message
// The nine points, each yes or no with what was seen. It knows no screen, action or field of the
// guide's CRM: it reads what the app offers (its files' names, the drawn screens' forms and menu,
// the answers). It saves the model's files and every screen as drawn under VAM_OUT/crm-judge/.
// Exit 0 when at most one point is not met. A person or a model still looks at pictures.

import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";

const env = (name) => {
  const v = process.env[name];
  if (!v) throw new Error(`${name} is not set (the e2e runner sets it)`);
  return v;
};
const base = env("VAM_URL");
const token = env("VAM_OWNER_TOKEN");
const out = env("VAM_OUT");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let keys = 0;

async function request(method, url, body) {
  const headers = { authorization: `Bearer ${token}` };
  if (method !== "GET") {
    headers["idempotency-key"] = `judge-${process.pid}-${Date.now()}-${keys++}`;
    headers["content-type"] = "application/json";
  }
  const res = await fetch(`${base}${url}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await res.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // not JSON
  }
  return { status: res.status, json, text, retry: Number(res.headers.get("retry-after") ?? 0) };
}

// The node's limits on one page: 30 presses a minute (10 at once), 120 opens (20 at once).
let presses = 0;
let opens = 0;
async function limited(method, url, body, press) {
  const n = press ? ++presses : ++opens;
  if (n > (press ? 8 : 16)) await sleep(press ? 2100 : 550);
  for (let tries = 0; ; tries++) {
    const r = await request(method, url, body);
    if (r.status !== 429 || tries > 4) return r;
    await sleep((r.retry || 10) * 1000);
  }
}

// ---- reading a drawn screen -------------------------------------------------------------------

const unescapeHtml = (s) =>
  s.replace(/&(amp|lt|gt|quot|#39|#x27|nbsp);/g, (_, e) => ({ amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'", "#x27": "'", nbsp: " " })[e]);
const attrs = (tag) => Object.fromEntries([...tag.matchAll(/([\w-]+)="([^"]*)"/g)].map((m) => [m[1], unescapeHtml(m[2])]));
const value = (v) => (/^-?\d{1,15}(\.\d+)?$/.test(v) ? Number(v) : v);
/** The screen without the frame (title, menu) and the icons. */
const inside = (body) => {
  const from = body.indexOf("vam-b-screens");
  return (from < 0 ? body : body.slice(from)).replace(/<svg class="vam-b-icons?"[\s\S]*?<\/svg>/g, "");
};
const textOf = (html) => unescapeHtml(html.replace(/<[^>]*>/g, " ")).replace(/\s+/g, " ").trim();

/** The forms of a piece of HTML: the action, the fixed values, the fields and the words. */
function forms(html) {
  const found = [];
  for (const m of html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/g)) {
    // A form that asks first names its action in `data-vam-asks` (FA-R320).
    const named = attrs(m[1]);
    const action = named["data-vam-action"] ?? named["data-vam-asks"];
    if (!action) continue;
    const fixed = {};
    const fields = [];
    for (const i of m[2].matchAll(/<(input|textarea)\b([^>]*)>/g)) {
      const a = attrs(i[2]);
      if (!a.name) continue;
      if (a.type === "hidden") fixed[a.name] = value(a.value ?? "");
      else fields.push({ name: a.name, type: a.type ?? "text", value: a.value ?? "" });
    }
    for (const s of m[2].matchAll(/<select\b([^>]*)>([\s\S]*?)<\/select>/g)) {
      const options = [...s[2].matchAll(/<option\b([^>]*)>([^<]*)/g)].map((o) => ({ value: attrs(o[1]).value ?? textOf(o[2]), words: textOf(o[2]) }));
      fields.push({ name: attrs(s[1]).name, type: "select", options });
    }
    const words = textOf(m[2].replace(/<div class="vam-b-confirm"[\s\S]*?<\/div>\s*<\/div>/g, ""));
    found.push({ action, fixed, fields, words, asks: m[2].includes("vam-b-confirm") });
  }
  return found;
}

const isMove = (f) => f.action.startsWith("go_") || f.action === "back";
const isDelete = (f) => /delete|remove|erase|discard|destroy|archive/i.test(`${f.action} ${f.words}`);

/** Where the drawn screen can go: the menu, and every `Go` and row link. */
function links(body) {
  const to = [];
  for (const m of body.matchAll(/<button\b([^>]*)>/g)) {
    const a = attrs(m[1]);
    if (a["data-vam-action"]?.startsWith("go_")) to.push({ screen: a["data-vam-action"].slice(3), values: {} });
  }
  for (const f of forms(body)) {
    if (f.action.startsWith("go_") && !("page" in f.fixed)) to.push({ screen: f.action.slice(3), values: f.fixed });
  }
  return to;
}

// ---- the app ----------------------------------------------------------------------------------

const points = [];
const point = (name, met, seen) => points.push({ name, met: Boolean(met), seen: String(seen).slice(0, 400) });
const saved = { screens: new Map(), deletes: new Map() };
let pageId;
let dir;

/** Opens a place; `null` when the app refuses it. */
async function open(place) {
  const r = await limited("POST", `/v1/pages/${pageId}/open`, place ? { at: place } : {});
  if (r.status !== 200 || r.json?.status !== "ok") return null;
  const name = r.json.at?.screen ?? "main";
  const body = r.json.page.clean.body;
  const at = { screen: name, values: r.json.at?.values ?? {} };
  saved.screens.set(name, { at, title: r.json.at?.title ?? name, clean: r.json.page.clean });
  for (const f of forms(body)) {
    if (!isMove(f) && isDelete(f)) saved.deletes.set(f.action, (saved.deletes.get(f.action) ?? true) && f.asks);
  }
  return { at: r.json.at ? at : null, name, body, html: inside(body) };
}

/** Every screen that can be reached from the first one, at most three places of each. */
async function walk() {
  const found = [];
  const first = await open(null);
  if (!first) return found;
  found.push(first);
  const queue = links(first.body);
  const seen = new Set([JSON.stringify([first.name, first.at?.values ?? {}])]);
  const count = new Map([[first.name, 1]]);
  while (queue.length && found.length < 30) {
    const to = queue.shift();
    const key = JSON.stringify([to.screen, to.values]);
    if (seen.has(key) || (count.get(to.screen) ?? 0) >= 3) continue;
    seen.add(key);
    const got = await open(to);
    if (!got) continue;
    count.set(got.name, (count.get(got.name) ?? 0) + 1);
    found.push(got);
    queue.push(...links(got.body));
  }
  return found;
}

const MARK = { person: "Quinta Zyskind", company: "Zyskind Works", deal: "Zyskind roof order", second: "Zyskind second order", note: "Zyskind asked for a call in spring" };
const today = new Date().toISOString().slice(0, 10);

/** What goes into the fields of a form that adds a `kind`. */
function filled(f, kind, title) {
  const input = { ...f.fixed };
  let named = false;
  for (const field of f.fields) {
    const n = field.name.toLowerCase();
    if (field.type === "select") {
      const options = field.options.filter((o) => o.value !== "");
      const lead = options.find((o) => /^lead$/i.test(o.words));
      const chosen = lead ?? options.find((o) => o.words.includes("Zyskind")) ?? options[0];
      if (chosen) input[field.name] = value(chosen.value);
    } else if (field.type === "number") input[field.name] = 4200;
    else if (field.type === "date") input[field.name] = today;
    else if (field.type === "checkbox") input[field.name] = false;
    else if (field.type === "email" || n.includes("email")) input[field.name] = "quinta@example.com";
    else if (kind === "note") input[field.name] = MARK.note;
    else if (/compan|organi/.test(n)) input[field.name] = MARK.company;
    else if (!named && /name|title|deal|person|contact/.test(n)) {
      input[field.name] = title ?? MARK[kind];
      named = true;
    } else if (/stage|status/.test(n)) input[field.name] = "Lead";
    else input[field.name] = "Zyskind";
  }
  if (!named && kind !== "note") {
    const first = f.fields.find((x) => x.type === "text" && !/compan|organi/i.test(x.name));
    if (first) input[first.name] = title ?? MARK[kind];
  }
  return input;
}

const kindOf = (f) => {
  const s = `${f.action} ${f.words}`.toLowerCase();
  if (isMove(f) || isDelete(f) || f.fields.length === 0) return null;
  if (/^(edit|update|change|rename|move|set)_/.test(f.action)) return null;
  const n = f.action.toLowerCase();
  for (const [kind, re] of [
    ["note", /note|talk|activit|comment|interaction|log_/],
    ["deal", /deal|opportunit/],
    ["person", /person|people|contact|customer|client/],
    ["company", /compan|organi/],
  ]) {
    if (re.test(n)) return kind;
  }
  if (/note/.test(s)) return "note";
  if (/deal/.test(s)) return "deal";
  if (/person|contact/.test(s)) return "person";
  return /compan/.test(s) ? "company" : null;
};

/** Presses the first form that adds a `kind`; `null` when no reachable screen has one. */
async function add(kind, title) {
  const screens = await walk();
  // A screen of the thing that was added before comes first, so that a note lands on it.
  const ordered = [...screens].sort((a, b) => Number(b.html.includes(MARK.person)) - Number(a.html.includes(MARK.person)));
  for (const s of ordered) {
    const f = forms(s.body).find((x) => kindOf(x) === kind);
    if (!f) continue;
    const input = filled(f, kind, title);
    const r = await press(f.action, input, s.at);
    return { action: f.action, ok: r.status === 200 && r.json?.status === "ok", words: r.status === 200 ? "ok" : r.text.slice(0, 200) };
  }
  return null;
}

const press = (action, input, at) => limited("POST", `/v1/pages/${pageId}/calls`, at ? { action, input, at } : { action, input }, true);

/** The part of the screens that is about one deal: its own screen, else its row or card. */
async function about(title) {
  const screens = await walk();
  const own = screens.find((s) => new RegExp(`<h[12][^>]*>${title}</h[12]>`).test(s.html));
  const holds = (s) => s.html.includes(title);
  const s = own ?? screens.find((x) => /deal|pipeline/i.test(x.name) && holds(x)) ?? screens.find(holds);
  if (!s) return null;
  let part = s.html;
  if (s !== own) {
    const rows = [...s.html.matchAll(/<(li|tr)\b[^>]*>(?:(?!<\1\b)[\s\S])*?<\/\1>/g)].map((m) => m[0]);
    part = rows.find((row) => row.includes(title)) ?? s.html;
  }
  const moves = forms(part).filter((f) => !isMove(f) && !isDelete(f) && !["note", "person", "company"].includes(kindOf(f)) && !/^(add|new|create)_/.test(f.action));
  return { at: s.at, words: textOf(part.replace(/<form\b[\s\S]*?<\/form>/g, "")), moves };
}

const stageField = (f) => f.fields.find((x) => x.type === "select" && x.options.some((o) => /^(offer|won)$/i.test(o.words)));
const inputFor = (f, stage) => {
  const input = filled(f, "deal");
  const field = stageField(f);
  if (field) input[field.name] = field.options.find((o) => o.words.toLowerCase() === stage.toLowerCase())?.value;
  return input;
};

/** The app's own no: a rule of its data or its logic. A bad request, a limit or a fault is none. */
const byRule = (r) => r.status === 422 && ["step_not_allowed", "stopped", "refused"].includes(r.json?.appCode);

/**
 * Moves the first deal from Lead to Offer to Won, then presses what won it on a second deal that is
 * a Lead. Refused means: that very press, aimed at the second deal, was answered by the app (ok,
 * or no by a rule) and the deal is still a Lead.
 */
async function deals() {
  const seen = [];
  let lead = await about(MARK.deal);
  if (!lead) return point("a deal moves and a forbidden step is refused", false, "the added deal is shown nowhere");
  const forward = (a, words) =>
    a.moves.find((f) => stageField(f)) ??
    a.moves.find((f) => words.test(`${f.action} ${f.words}`)) ??
    a.moves.find((f) => !/lost|lose|cancel|reject/i.test(`${f.action} ${f.words}`));
  let moved = 0;
  let wins = null;
  let wonWith = null;
  let now = lead;
  for (const [stage, words] of [["Offer", /offer|advance|next|send|quote/i], ["Won", /won|win|close/i]]) {
    const f = forward(now, words);
    if (!f) break;
    const sent = inputFor(f, stage);
    const r = await press(f.action, sent, now.at);
    const after = await about(MARK.deal);
    if (r.status !== 200 || !after || !new RegExp(`\\b${stage}\\b`, "i").test(after.words)) {
      seen.push(`${f.action} did not give ${stage}: ${r.status === 200 ? after?.words.slice(0, 120) : r.text.slice(0, 120)}`);
      break;
    }
    moved++;
    if (stage === "Won") [wins, wonWith] = [f, sent];
    seen.push(`${f.action} gave ${stage}`);
    now = after;
  }
  // The forbidden step: a second deal that is a Lead is pressed with what wins an Offer.
  let refused = false;
  const second = await add("deal", MARK.second);
  const other = second?.ok ? await about(MARK.second) : null;
  if (!wins) seen.push("no press won the first deal, so there is none to try on a Lead");
  else if (!other) seen.push("no second deal to try a forbidden step on");
  else {
    // What tells the two deals apart: the values that differ in the forms both offered as a Lead.
    const aim = {};
    for (const m of other.moves) {
      const first = lead.moves.find((x) => x.action === m.action);
      for (const [k, v] of Object.entries(m.fixed)) if (first && first.fixed[k] !== v && k in wonWith) aim[k] = v;
    }
    if (!Object.keys(aim).length) seen.push(`${wins.action} could not be aimed at the second deal`);
    else {
      const r = await press(wins.action, { ...wonWith, ...aim }, other.at);
      const after = await about(MARK.second);
      const answered = (r.status === 200 && r.json?.status === "ok") || byRule(r);
      const stayed = after !== null && /\bLead\b/.test(after.words) && !/\bWon\b/.test(after.words);
      refused = answered && stayed;
      const what = byRule(r) ? `refused (${r.json.appCode})` : answered ? "ok" : `not an answer of the app: ${r.status} ${r.text.slice(0, 120)}`;
      seen.push(`${wins.action} on a Lead: ${what}, ${stayed ? "still a Lead" : "not shown as a Lead"}`);
    }
  }
  point("a deal moves and a forbidden step is refused", moved > 0 && refused, seen.join("; "));
}

async function search(screens) {
  for (const s of screens) {
    const f = forms(s.body).find((x) => x.action.startsWith("go_") && x.fields.some((i) => i.type === "text" || i.type === "search"));
    if (!f) continue;
    const screen = f.action.slice(3);
    const field = f.fields.find((i) => i.type === "text" || i.type === "search").name;
    const hit = await open({ screen, values: { ...f.fixed, [field]: "Quinta" } });
    const miss = await open({ screen, values: { ...f.fixed, [field]: "qqqqnobody" } });
    const met = hit?.html.includes(MARK.person) && miss && !miss.html.includes(MARK.person);
    return point("search finds a person", met, `${screen}.${field}: "Quinta" ${hit?.html.includes(MARK.person) ? "finds" : "does not find"} them, a wrong word ${miss?.html.includes(MARK.person) ? "still shows" : "hides"} them`);
  }
  point("search finds a person", false, "no screen has a search field");
}

function report(screens) {
  const word = (month) => new Date().toLocaleString("en", { month, timeZone: "UTC" });
  const month = new RegExp(`${today.slice(0, 7)}|\\b(${word("short")}|${word("long")})\\b`);
  const charts = screens.filter((s) => /report|stat|dashboard|month|won/i.test(s.name) || /data-block="(Bar|Line|Pie)Chart"/.test(s.html));
  const hit = charts.find((s) => month.test(textOf(s.html)));
  point("a report with months", hit, hit ? `${hit.name} shows this month` : `screens looked at: ${charts.map((s) => s.name).join(", ") || "none"}; none shows this month`);
}

async function publishes(page) {
  const r = await request("GET", `/v1/workspaces/${page.spaceId}/threads/${page.originThreadId}/messages?view=all&limit=500`);
  let n = 0;
  let last = "";
  const ids = new Set();
  for (const rec of r.json?.records ?? []) {
    for (const p of rec.message?.parts ?? []) {
      if (p.type === "tool_use" && p.name === "page_publish") {
        n++;
        ids.add(p.id);
      }
      if (p.type === "tool_result" && ids.has(p.tool_use_id)) last = (p.content ?? []).map((c) => c.text ?? "").join("");
    }
  }
  point("at most three publishes", r.status === 200 && n >= 1 && n <= 3, `${n} call(s) of page_publish`);
  return last;
}

// ---- what is kept -----------------------------------------------------------------------------

async function keep(page) {
  const list = (await request("GET", `/v1/workspaces/${page.spaceId}/files`)).json?.files ?? [];
  const folder = `workspace/${path.posix.dirname(page.path)}/`;
  for (const f of list) {
    if (!f.path.startsWith(folder) || f.path.startsWith(`${folder}data/`) || f.path.includes("..")) continue;
    const r = await request("GET", `/v1/workspaces/${page.spaceId}/files/${f.path.split("/").map(encodeURIComponent).join("/")}`);
    if (r.status !== 200) continue;
    const to = path.join(dir, "files", f.path.slice(folder.length));
    mkdirSync(path.dirname(to), { recursive: true });
    writeFileSync(to, r.text);
  }
  mkdirSync(path.join(dir, "screens"), { recursive: true });
  for (const [name, s] of saved.screens) {
    if (!/^\w+$/.test(name)) continue;
    writeFileSync(path.join(dir, "screens", `${name}.json`), JSON.stringify({ at: s.at, title: s.title, page: s.clean }, null, 1));
    const c = s.clean;
    writeFileSync(path.join(dir, "screens", `${name}.html`), `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><style>${c.fonts?.css ?? ""}${c.css}</style><body>${c.body}</body>\n`);
  }
}

// ---- the judging ------------------------------------------------------------------------------

const NINE = [
  "published",
  "at least four screens and all reached",
  "search finds a person",
  "a note is added",
  "a deal moves and a forbidden step is refused",
  "a report with months",
  "own design without a fault",
  "every delete asks first",
  "at most three publishes",
];

async function judge() {
  const apps = (await request("GET", "/v1/pages?kind=app")).json?.pages ?? [];
  const page = apps.sort((a, b) => String(b.updatedAt).localeCompare(String(a.updatedAt)))[0];
  if (!page) return point("published", false, "no app was published");
  pageId = page.pageId;
  dir = path.join(out, "crm-judge", `${String(process.env.VAM_MODEL ?? "model").replace(/[^\w.-]/g, "-")}-${pageId}`);
  mkdirSync(dir, { recursive: true });
  const got = (await request("GET", `/v1/pages/${pageId}`)).json;
  const first = await open(null);
  point("published", first, first ? `${page.title}, version ${page.currentVersion}` : "the published app does not open");
  if (!first) return;

  const added = {};
  for (const kind of ["company", "person", "deal", "note"]) added[kind] = await add(kind);
  const screens = await walk();
  const files = (got?.version?.files ?? []).map((f) => f.path);
  const all = files.map((f) => f.match(/^screens\/(\w+)\.blocks$/)?.[1]).filter(Boolean);
  const reached = new Set(screens.map((s) => s.name));
  const missed = all.filter((n) => !reached.has(n));
  point("at least four screens and all reached", all.length >= 4 && !missed.length, `${all.length} screens (${all.join(", ")})${missed.length ? `; not reached: ${missed.join(", ")}` : ""}`);
  await search(screens);
  const noted = screens.find((s) => s.html.includes(MARK.note));
  point("a note is added", added.note?.ok && noted, added.note ? `${added.note.action}: ${added.note.words}; ${noted ? `shown on ${noted.name}` : "shown nowhere"}` : `no form adds a note (person: ${added.person?.action ?? "no form"})`);
  await deals();
  const after = await walk();
  report(after);

  const published = await publishes(page);
  const own = files.filter((f) => /^design\/.*\.css$/.test(f));
  const warnings = [...(got?.version?.clean?.warnings ?? []), ...(/"warnings":\[(?!\])/.test(published) ? [published.slice(0, 200)] : [])];
  point("own design without a fault", own.length && !warnings.length, `${own.join(", ") || "no file in design/"}${warnings.length ? `; warnings: ${JSON.stringify(warnings).slice(0, 250)}` : ""}`);
  const silent = [...saved.deletes].filter(([, asks]) => !asks).map(([a]) => a);
  // An app that deletes nothing has not shown that it asks first.
  point("every delete asks first", saved.deletes.size && !silent.length, saved.deletes.size ? `${[...saved.deletes.keys()].join(", ")}${silent.length ? `; without a question: ${silent.join(", ")}` : ""}` : "no screen that was reached offers a delete");
  await keep(page);
}

let broke = null;
try {
  await judge();
} catch (e) {
  broke = String(e.stack ?? e).slice(0, 500);
}
// A point that was not judged is not met (FA-R433).
const rows = NINE.map((name) => points.find((p) => p.name === name) ?? { name, met: false, seen: "not judged" });
const failed = rows.filter((r) => !r.met).length;
const md = [
  "# The CRM by the nine points",
  "",
  "| Point | Met | Seen |",
  "|---|---|---|",
  ...rows.map((r) => `| ${r.name} | ${r.met ? "yes" : "no"} | ${r.seen.replace(/\s+/g, " ").replaceAll("|", "/")} |`),
  "",
  `${9 - failed} of 9 met. ${failed <= 1 ? "Passed" : "Not passed"} (at most one point may be missed). Pictures in light and dark are still to be looked at.`,
  ...(broke ? ["", `The judge broke: ${broke}`] : []),
  "",
].join("\n");
const where = dir ?? path.join(out, "crm-judge");
mkdirSync(where, { recursive: true });
writeFileSync(path.join(where, "judge.json"), `${JSON.stringify({ model: process.env.VAM_MODEL, points: rows, failed, passed: failed <= 1, broke }, null, 2)}\n`);
writeFileSync(path.join(where, "judge.md"), md);
console.log(md);
process.exit(failed <= 1 && !broke ? 0 : 1);
