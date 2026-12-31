// Measures the speed of apps (full-apps FA-R420 to FA-R423) on the node of the scenario
// `a-crm-with-many-people-is-measured`, which publishes the example CRM and fills it first.
// Node without packages. Run it through the runner, never by hand:
//   scripts/e2e/run.sh --firecracker --scenarios a-crm-with-many-people-is-measured --budget 60m --scenario-budget 55m
//   scripts/apps-speed.sh --kit DIR      (a node with real small machines)
// VAM_SPEED_ROUNDS (40) and VAM_SPEED_EXTRA_ROUNDS (5) make a shorter trial run, which is not a
// measurement. It writes apps-speed.json and apps-speed.md into the run's folder (VAM_OUT).

import { execFileSync } from "node:child_process";
import { closeSync, openSync, readFileSync, readSync, readdirSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const env = (name) => {
  const v = process.env[name];
  if (!v) throw new Error(`${name} is not set (the e2e runner sets it)`);
  return v;
};
const base = env("VAM_URL");
const token = env("VAM_OWNER_TOKEN");
const out = env("VAM_OUT");
const logPath = env("VAM_LOG");
const mock = process.env.VAM_MOCK_SCRIPT ?? "";
const crm = process.argv[2];
if (!crm) throw new Error("usage: apps-speed.mjs <pageId of the CRM>");
const ROUNDS = Number(process.env.VAM_SPEED_ROUNDS ?? 40);
const EXTRA = Number(process.env.VAM_SPEED_EXTRA_ROUNDS ?? 5);
// The sweep that puts an idle app's machine to sleep runs every 10 s; the scenario sets 5 s idle.
const SLEEP_MS = 17000;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let keys = 0;
const key = () => `speed-${process.pid}-${Date.now()}-${keys++}`;

// ---- requests ---------------------------------------------------------------------------------

async function request(method, url, body, type = "application/json") {
  const headers = { authorization: `Bearer ${token}` };
  if (method !== "GET") headers["idempotency-key"] = key();
  if (body !== undefined) headers["content-type"] = type;
  const sent = performance.now();
  const res = await fetch(`${base}${url}`, {
    method,
    headers,
    body: body === undefined || type !== "application/json" ? body : JSON.stringify(body),
  });
  const text = await res.text();
  const ms = performance.now() - sent;
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // not JSON
  }
  return { status: res.status, json, text, ms, retry: Number(res.headers.get("retry-after") ?? 0) };
}

async function ok(method, url, body, type) {
  const r = await request(method, url, body, type);
  if (r.status < 200 || r.status > 299) throw new Error(`${method} ${url} -> ${r.status} ${r.text.slice(0, 300)}`);
  return r;
}

// The node's limits on one page: 30 presses a minute (10 at once), 120 opens (20 at once).
const paced = new Map();
async function pace(what, gap) {
  const last = paced.get(what) ?? 0;
  const wait = last + gap - Date.now();
  if (wait > 0) await sleep(wait);
  paced.set(what, Date.now());
}

let refusals = 0;
/** One open or press. A 429 is no measurement: it waits and sends again. */
async function call(kind, page, body) {
  for (let tries = 0; tries < 6; tries++) {
    await pace(`${kind} ${page}`, kind === "press" ? 2100 : 550);
    const r = await request("POST", `/v1/pages/${page}/${kind === "press" ? "calls" : "open"}`, body);
    if (r.status === 429) {
      refusals++;
      await sleep((r.retry || 10) * 1000);
      continue;
    }
    if (r.status !== 200 || r.json?.status !== "ok") {
      throw new Error(`${kind} on ${page} -> ${r.status} ${r.text.slice(0, 400)}`);
    }
    return r;
  }
  throw new Error(`${kind} on ${page}: still refused`);
}

// ---- the node's own times (VAM_TIMING, FA-R421) -------------------------------------------------

const logSize = () => {
  try {
    return statSync(logPath).size;
  } catch {
    return 0;
  }
};

/** The last `app timing` line for `kind` on `page` written after `from`. */
async function parts(from, kind, page) {
  for (let tries = 0; tries < 20; tries++) {
    const size = logSize();
    if (size > from) {
      const buf = Buffer.alloc(size - from);
      const fd = openSync(logPath, "r");
      readSync(fd, buf, 0, buf.length, from);
      closeSync(fd);
      const lines = buf.toString().split("\n").filter((l) => l.includes(`app timing: kind=${kind} page=${page} `));
      if (lines.length) {
        const found = {};
        for (const [, name, us] of lines.at(-1).matchAll(/ (\w+)_us=(\d+)/g)) found[name] = Number(us) / 1000;
        return found;
      }
    }
    await sleep(25);
  }
  return null;
}

/** One measured step: the answer time as the caller sees it, what VAM says, and the parts. */
async function measured(kind, page, body) {
  const from = logSize();
  const r = await call(kind, page, body);
  return {
    ms: r.ms,
    durationMs: r.json.durationMs ?? null,
    coldStart: r.json.coldStart,
    parts: await parts(from, kind, page),
    r,
  };
}

const sorted = (a) => [...a].sort((x, y) => x - y);
const middle = (a) => {
  const s = sorted(a);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
/** The value that 95 of 100 are faster than or equal to (nearest rank). */
const slowEnd = (a) => sorted(a)[Math.ceil(0.95 * a.length) - 1];
const round = (n) => (n === null || n === undefined ? n : Math.round(n * 10) / 10);

function summary(step, goals, rows) {
  const times = rows.map((r) => r.ms);
  const durations = rows.map((r) => r.durationMs).filter((d) => d !== null);
  const partNames = ["line", "machine", "core", "drawing", "checking"];
  const timed = rows.filter((r) => r.parts);
  const row = {
    step,
    n: rows.length,
    middleMs: round(middle(times)),
    slowMs: round(slowEnd(times)),
    durationMsMiddle: durations.length ? round(middle(durations)) : null,
    partsMiddleMs: timed.length
      ? Object.fromEntries(partNames.map((p) => [p, round(middle(timed.map((r) => r.parts[p] ?? 0)))]))
      : null,
  };
  if (goals) {
    row.goalMiddleMs = goals[0];
    row.goalSlowMs = goals[1];
    row.met = middle(times) <= goals[0] && slowEnd(times) <= goals[1];
    row.underTwiceGoal = middle(times) < 2 * goals[0];
  }
  return row;
}

// ---- agent runs ---------------------------------------------------------------------------------

let agentUrn;
let runs = 0;

/** A Space of its own for the agent: its own files, apps and machine. */
async function newSpace() {
  const r = await ok("POST", "/v1/spaces", { agentUrn });
  const spaceId = r.json?.spaceId ?? r.json?.space?.spaceId;
  if (!spaceId) throw new Error(`no Space was made: ${r.text.slice(0, 300)}`);
  return { spaceId };
}

/** The newest refusal of a publish in a Space, for the report. */
async function refusal(spaceId) {
  const threads = (await request("GET", `/v1/workspaces/${spaceId}/threads`)).json?.threads ?? [];
  for (const t of [...threads].reverse()) {
    const text = (await request("GET", `/v1/workspaces/${spaceId}/threads/${t.threadId}/messages?view=all&limit=100`)).text;
    const found = text.match(/page_refused: [^"\\]{0,200}/);
    if (found) return found[0];
  }
  return null;
}

/** One message to the agent; resolves when its run has ended well. */
async function message(label, place) {
  const spec = {
    agentRef: { resourceId: { urn: agentUrn }, version: { major: 1, minor: 0, patch: 0 } },
    workspaceRefUri: "volume://speed",
    spaceId: place.spaceId,
    threadRef: `speed-${runs++}`,
    idempotencyKey: key(),
    inputs: { prompt: `e2e-step:${label} ${label} ${mock}`, model: process.env.VAM_MODEL },
  };
  const started = performance.now();
  const r = await ok("POST", "/v1/runs", { spec });
  const id = r.json?.status?.runId?.urn;
  if (!id) throw new Error(`no run id: ${r.text.slice(0, 300)}`);
  for (;;) {
    const s = await ok("GET", `/v1/runs/${encodeURIComponent(id)}`);
    const state = String(s.json?.status?.state ?? s.json?.state ?? "");
    if (/SUCCEEDED/.test(state)) break;
    if (/FAILED|CANCELLED|TIMED_OUT/.test(state)) throw new Error(`run ${label} ended ${state}: ${s.text.slice(0, 300)}`);
    if (performance.now() - started > 180000) throw new Error(`run ${label} did not end: ${s.text.slice(0, 300)}`);
    await sleep(100);
  }
  return { ms: performance.now() - started, id };
}

// ---- the measuring ------------------------------------------------------------------------------

const results = { rounds: ROUNDS, extraRounds: EXTRA, goals: [], extra: [], notRun: [] };

async function personAt(n) {
  return { screen: "person", values: { id: 1 + ((n * 97) % 5000) } };
}

const got = (await ok("GET", `/v1/pages/${crm}`)).json;
const meta = got.page ?? got;
agentUrn = meta.agent?.urn;
const spaceId = meta.spaceId;
if (!agentUrn || !spaceId) throw new Error("the page does not say its agent and Space");

// The data is the one the scenario filled, kept through a publish (FA-R420).
const last = await call("open", crm, { at: { screen: "people", values: { page: 200 } } });
if (!JSON.stringify(last.json.page?.clean ?? {}).includes("Person 05000")) {
  throw new Error("the 5,000 people are not there after the publish: the data was not kept");
}
for (let i = 0; i < 3; i++) await call("open", crm, {});

// The awake rows hold only answers that found the machine awake. One that started a machine is
// dropped, counted and said, and another is measured in its place.
results.coldAmongAwake = 0;
const warm = [];
async function awake(step, goals, one) {
  const rows = [];
  for (let i = 0; rows.length < ROUNDS && i < 2 * ROUNDS; i++) {
    const row = await one(i);
    if (row.coldStart === false) rows.push(row);
    else results.coldAmongAwake++;
  }
  if (rows.length < ROUNDS) results.notRun.push(`${step}: only ${rows.length} of ${ROUNDS} found the machine awake`);
  if (rows.length) results.goals.push(summary(step, goals, rows));
  warm.push(...rows);
}

await awake("Open the app while its machine is awake", [100, 200], () => measured("open", crm, {}));
await awake("Change the screen", [200, 400], async (i) => measured("open", crm, { at: await personAt(i + 1) }));
await awake("A press with SQL (add_note)", [200, 400], async (i) => {
  const at = await personAt(i + 1);
  return measured("press", crm, { action: "add_note", input: { person: at.values.id, what: `Speed note ${i}` }, at });
});
await awake("A press with JavaScript (add_person)", [200, 400], async (i) => {
  const at = await personAt(i + 1);
  const input = { name: `Speed ${process.pid} ${Date.now()} ${i}`, company: "Speed works" };
  return measured("press", crm, { action: "add_person", input, at });
});

const coldRows = [];
let attempts = 0;
while (coldRows.length < ROUNDS && attempts < 2 * ROUNDS) {
  await sleep(SLEEP_MS);
  const row = await measured("open", crm, { at: await personAt(attempts++) });
  if (row.coldStart === true) coldRows.push(row);
}
if (coldRows.length < ROUNDS) results.notRun.push(`only ${coldRows.length} of ${ROUNDS} clicks found the machine asleep`);
if (coldRows.length) results.goals.push(summary("First click after the machine slept (open at a screen)", [500, 1000], coldRows));
if (results.coldAmongAwake) {
  results.notRun.push(`${results.coldAmongAwake} awake opens or presses started a machine; they are not counted in the awake rows`);
}
if (warm.some((r) => !r.parts)) results.notRun.push("some requests had no timing line of the node");

// ---- without goals (FA-R422) --------------------------------------------------------------------

const extra = (step, rows) => results.extra.push(summary(step, null, rows));
/** A part that fails is written as not run; the measuring goes on (FA-R433). */
async function part(name, work) {
  try {
    await work();
  } catch (e) {
    results.notRun.push(`${name}: ${String(e.message ?? e).slice(0, 300)}`);
  }
}

await part("four apps at once", async () => {
  const apps = [crm];
  for (let n = 2; n <= 4; n++) {
    const place = await newSpace();
    const list = async () => (await ok("GET", "/v1/pages?kind=app")).json.pages;
    const before = new Set((await list()).map((p) => p.pageId));
    // The same CRM in a Space of its own, without the made-up data.
    await message("write", place);
    await message("publish", place);
    const made = (await list()).find((p) => !before.has(p.pageId));
    if (!made) throw new Error(`app ${n} was not found`);
    apps.push(made.pageId);
  }
  for (const app of apps) await call("open", app, {});
  const opens = [];
  const presses = [];
  for (let i = 0; i < EXTRA; i++) {
    opens.push(...(await Promise.all(apps.map((app) => call("open", app, {}).then((r) => ({ ms: r.ms, durationMs: r.json.durationMs }))))));
    presses.push(
      ...(await Promise.all(
        apps.map((app) =>
          call("press", app, { action: "add_person", input: { name: `Four ${i} ${Date.now()}`, company: "Four" } }).then((r) => ({
            ms: r.ms,
            durationMs: r.json.durationMs,
          })),
        ),
      )),
    );
  }
  extra("Open, four apps at once", opens);
  extra("Press with JavaScript, four apps at once", presses);
});

await part("a press while the machine wakes", async () => {
  const rows = [];
  let tries = 0;
  while (rows.length < EXTRA && tries++ < 2 * EXTRA) {
    await sleep(SLEEP_MS);
    const opening = call("open", crm, {});
    await sleep(20);
    const at = await personAt(tries);
    const pressed = await call("press", crm, { action: "add_note", input: { person: at.values.id, what: "While waking" }, at });
    const open = await opening;
    if (open.json.coldStart === true) rows.push({ ms: pressed.ms, durationMs: pressed.json.durationMs });
  }
  if (!rows.length) throw new Error("the machine was never found asleep");
  extra("A press while the machine wakes", rows);
});

await part("a message and an upload while the app is open", async () => {
  const place = { spaceId };
  const messages = [];
  const uploads = [];
  for (let i = 0; i < EXTRA; i++) {
    await call("open", crm, {});
    messages.push({ ms: (await message("hello", place)).ms, durationMs: null });
    await call("open", crm, {});
    const r = await ok("PUT", `/v1/workspaces/${spaceId}/files/workspace/speed-upload.bin`, new Uint8Array(1024 * 1024).fill(i), "application/octet-stream");
    uploads.push({ ms: r.ms, durationMs: null });
  }
  extra("A message to the agent while the app is open (scripted model)", messages);
  extra("An upload of 1 MiB while the app is open", uploads);
});

await part("publishing an app of 40 screens", async () => {
  const place = await newSpace();
  await message("big", place);
  const first = await message("big-publish", place);
  const rows = [{ ms: first.ms, durationMs: null }];
  for (let i = 1; i < EXTRA; i++) {
    await message("big-touch", place);
    rows.push({ ms: (await message("big-publish", place)).ms, durationMs: null });
  }
  // The scripted model says "Published." whatever the tool said: the versions show it.
  const big = (await ok("GET", "/v1/pages?kind=app")).json.pages.find((p) => p.spaceId === place.spaceId);
  if (!(big?.currentVersion >= EXTRA)) {
    throw new Error(`the app of 40 screens was not published ${EXTRA} times: ${(await refusal(place.spaceId)) ?? "no refusal found"}`);
  }
  extra("Publishing an app of 40 screens (from the message to the run's end)", rows);
});

await part("the first start after the company's rules changed", async () => {
  await message("hello", await newSpace());
  const same = [];
  const changed = [];
  try {
    for (let i = 0; i < EXTRA; i++) {
      same.push({ ms: (await message("hello", await newSpace())).ms, durationMs: null });
      await ok("PUT", "/v1/node/theme", { appRules: `Show amounts in euros. Round ${i}.` });
      changed.push({ ms: (await message("hello", await newSpace())).ms, durationMs: null });
    }
  } finally {
    await ok("PUT", "/v1/node/theme", { appRules: "" });
  }
  extra("A first message in a new Space, rules unchanged (scripted model)", same);
  extra("A first message in a new Space, right after the rules changed", changed);
});

// The memory the host holds for the machine of an open app (FA-R422).
const firecrackers = () =>
  readdirSync("/proc")
    .filter((p) => /^\d+$/.test(p))
    .filter((p) => {
      try {
        return readFileSync(`/proc/${p}/comm`, "utf8").startsWith("firecracker");
      } catch {
        return false;
      }
    });
await part("memory of a machine with an app open", async () => {
  const samples = [];
  for (let i = 0; i < EXTRA; i++) {
    await sleep(SLEEP_MS);
    const before = new Set(firecrackers());
    await call("open", crm, {});
    let added = firecrackers().filter((p) => !before.has(p));
    // Another machine may start at the same time: the app's is the one of an app session.
    const ofApp = added.filter((p) => readFileSync(`/proc/${p}/cmdline`, "utf8").includes("sess-app-"));
    if (ofApp.length) added = ofApp;
    if (added.length !== 1) throw new Error(`no one new Firecracker process (${added.length}); a node with process guests has none`);
    const rollup = readFileSync(`/proc/${added[0]}/smaps_rollup`, "utf8");
    const kib = (name) => Number(rollup.match(new RegExp(`^${name}:\\s+(\\d+) kB`, "m"))?.[1] ?? 0);
    samples.push({ rssMiB: round(kib("Rss") / 1024), pssMiB: round(kib("Pss") / 1024) });
  }
  results.memory = samples;
});

// ---- the report ---------------------------------------------------------------------------------

const commit = () => {
  try {
    return execFileSync("git", ["-c", "safe.directory=*", "rev-parse", "HEAD"], { stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
  } catch {
    return "unknown";
  }
};
const node = (await request("GET", "/v1/node")).json?.status ?? {};
results.commit = commit();
results.node = { version: node.build?.version ?? null, guestMode: node.guestMode ?? null };
results.machine = {
  cpu: os.cpus()[0]?.model ?? "unknown",
  cores: os.cpus().length,
  memoryGiB: round(os.totalmem() / 2 ** 30),
  kernel: os.release(),
  arch: os.arch(),
};
results.data = { people: 5000, notes: 20000, seed: 42 };
results.refused429 = refusals;
results.measuredAt = new Date().toISOString();
if (ROUNDS < 40) results.notRun.push(`a trial run of ${ROUNDS} rounds: not the measurement of FA-R420, which takes 40`);
if (results.node.guestMode !== "vm") {
  results.notRun.push("this node has no small machines (guests are host processes): the numbers say nothing about FA-R420");
}

const table = (head, rows) => [head, head.replace(/[^|]+/g, "---"), ...rows].join("\n");
const cell = (v) => (v === null || v === undefined ? "-" : String(v));
const m = results.machine;
const md = [
  "# Speed of apps",
  "",
  `Commit ${results.commit}, VAM ${cell(results.node.version)}, guests: ${cell(results.node.guestMode)}. Measured ${results.measuredAt}.`,
  `Machine: ${m.cores} cores (${m.cpu}), ${m.memoryGiB} GiB, ${m.arch}, kernel ${m.kernel}. Another machine may be faster or slower.`,
  `The CRM holds ${results.data.people} people and ${results.data.notes} notes. Times are milliseconds from the request to the last byte, as a caller on the same machine counts them.`,
  "",
  table(
    "| Step | n | Middle | Slow end | Goal middle | Goal slow end | Met | VAM's durationMs |",
    results.goals.map(
      (r) => `| ${r.step} | ${r.n} | ${r.middleMs} | ${r.slowMs} | ${r.goalMiddleMs} | ${r.goalSlowMs} | ${r.met ? "yes" : "no"} | ${cell(r.durationMsMiddle)} |`,
    ),
  ),
  "",
  "Where the time went (middle of each part; checking is all of VAM's own work that is none of the others):",
  "",
  table(
    "| Step | Line | Machine | Core | Drawing | Checking |",
    results.goals
      .filter((r) => r.partsMiddleMs)
      .map((r) => `| ${r.step} | ${Object.values(r.partsMiddleMs).join(" | ")} |`),
  ),
  "",
  "Without goals:",
  "",
  table(
    "| Step | n | Middle | Slow end |",
    results.extra.map((r) => `| ${r.step} | ${r.n} | ${r.middleMs} | ${r.slowMs} |`),
  ),
  "",
  results.memory
    ? `Memory the host holds for the machine of an open app (MiB, Rss / Pss): ${results.memory.map((s) => `${s.rssMiB} / ${s.pssMiB}`).join(", ")}.`
    : "Memory of a machine with an app open: not measured.",
  "",
  results.notRun.length ? ["Not run or not counted:", ...results.notRun.map((n) => `- ${n}`)].join("\n") : "Everything ran.",
  "",
].join("\n");
writeFileSync(path.join(out, "apps-speed.json"), `${JSON.stringify(results, null, 2)}\n`);
writeFileSync(path.join(out, "apps-speed.md"), md);
console.log(md);
