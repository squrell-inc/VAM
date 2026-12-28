// The local blocks lab. No packages needed: `node server.mjs`, then open http://localhost:4810
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { fill } from "./template.mjs";
import { designProblems } from "./rules.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const PORT = Number(process.env.PORT || 4810);
const CORE = process.env.LAB_CORE ?? path.join(here, "core/target/release/blocks-lab-core");
const DRAW = process.env.LAB_DRAW || path.join(here, "draw/target/release/blocks-lab-draw");
const APPS = path.join(here, "apps");
const EDITABLE = ["page.blocks", "design.css", "look.json"];
const filesOf = (app) => !onCore(app) ? EDITABLE
  : fs.readdirSync(path.join(APPS, app), { recursive: true }).filter((f) => /\.(blocks|css|html|js|sql|json)$/.test(f)).map((f) => f.split(path.sep).join("/")).sort();
const states = new Map(); // the data of each app and version, in memory: a restart or Reset starts again
const listeners = new Set();

const apps = () => fs.readdirSync(APPS).filter((n) => fs.existsSync(path.join(APPS, n, "page.json")) || onCore(n)).sort();
const read = (app, file) => { try { return fs.readFileSync(path.join(APPS, app, file), "utf8"); } catch { return ""; } };
const house = () => { try { return fs.readFileSync(path.join(here, "house.css"), "utf8"); } catch { return ""; } };
const stateOf = (app, view) => {
  const key = `${app}/${view}`;
  if (!states.has(key)) states.set(key, JSON.parse(read(app, "snapshot.json")));
  return states.get(key);
};

function run(cmd, args, input, ms) {
  return new Promise((resolve, reject) => {
    const child = spawn(cmd, args, { cwd: here, timeout: ms });
    let out = "", err = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (err += d));
    child.on("error", reject);
    child.on("close", (code) => (code === 0 ? resolve(out) : reject(new Error(err.slice(-1500) || `stopped with ${code}`))));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(input));
  });
}

/** An app with an `app.blocks` runs on the Rust core: one database and one session, for the person and the agent. */
const onCore = (app) => fs.existsSync(path.join(APPS, app, "app.blocks"));
const dbOf = (app) => path.join(here, ".state", `${app}.db`);
const sessions = new Map();
let turn = Promise.resolve();
function core(app, event) {
  // One at a time, so a press always starts from the session that the last one left.
  return (turn = turn.catch(() => {}).then(async () => {
    fs.mkdirSync(path.join(here, ".state"), { recursive: true });
    const out = JSON.parse(await run(CORE, [], { app: path.join(APPS, app), db: dbOf(app), session: sessions.get(app) ?? {}, event }, 10000));
    if (out.session) sessions.set(app, out.session);
    let look = {}; try { look = JSON.parse(read(app, "look.json") || "{}"); } catch {}
    if (out.page) {
      const notes = filesOf(app).filter((f) => f.endsWith(".css")).flatMap((f) => designProblems(read(app, f).replace(/@import "[\w./-]+";/g, "")).map((p) => p.replace("design.css", f)));
      const own = out.page.css.indexOf("/* own */");
      out.page.css = `${out.page.css.slice(0, own)}\n${house()}\n${notes.length ? "" : out.page.css.slice(own)}`;
      out.notes = notes;
    }
    return { ...out, look };
  }));
}

/** Views: `blocks` as VAM draws it today, `guided` the same with the house and app design, `free` HTML with data holes. */
async function draw(app, view) {
  if (onCore(app)) return core(app, { type: "open" });
  const data = stateOf(app, view);
  let look = {}, notes = [];
  if (view !== "blocks") try { look = JSON.parse(read(app, "look.json") || "{}"); } catch (e) { notes.push(`look.json: ${e.message}`); }
  if (view === "free") {
    let html;
    try { html = fill(read(app, "free.html"), data); } catch (e) { return { error: `free.html: ${e.message}` }; }
    return { ...JSON.parse(await run(DRAW, [], { html }, 10000)), notes };
  }
  const answer = JSON.parse(await run(DRAW, [], { program: read(app, "page.blocks"), manifest: JSON.parse(read(app, "page.json")), data }, 10000));
  if (answer.page && view === "guided") {
    const own = read(app, "design.css");
    notes.push(...designProblems(own));
    answer.page.css += `\n${house()}\n${notes.length ? "" : own}`;
  }
  return { ...answer, look: view === "guided" ? look : {}, notes };
}

async function press(app, view, name, values) {
  const manifest = JSON.parse(read(app, "page.json"));
  if (!Object.hasOwn(manifest.actions, name)) throw new Error(`no button named ${name}`);
  const input = { action: name, input: values, state: stateOf(app, view), today: new Date().toLocaleDateString("en-CA") };
  const out = JSON.parse(await run("python3", [path.join(APPS, app, "handler.py")], input, 10000));
  states.set(`${app}/${view}`, out.state);
  return out.message;
}

const body = (req) => new Promise((resolve, reject) => {
  let s = "";
  req.on("data", (d) => { s += d; if (s.length > 1e6) reject(new Error("too large")); });
  req.on("end", () => { try { resolve(JSON.parse(s || "{}")); } catch (e) { reject(e); } });
});
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
const VIEWS = ["blocks", "guided", "free"];

http.createServer(async (req, res) => {
  const send = (code, value) => { res.writeHead(code, { "content-type": "application/json", "cache-control": "no-store" }); res.end(JSON.stringify(value)); };
  try {
    // Only this computer's own page may talk to the lab: another website open in the browser may not.
    const hosts = [`localhost:${PORT}`, `127.0.0.1:${PORT}`];
    if (!hosts.includes(req.headers.host)) return send(403, { error: "wrong host" });
    if (req.method !== "GET" && !hosts.some((h) => req.headers.origin === `http://${h}`)) return send(403, { error: "wrong origin" });
    const url = new URL(req.url, `http://localhost:${PORT}`);
    if (url.pathname === "/events") {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
      res.write(":\n\n");
      listeners.add(res);
      return req.on("close", () => listeners.delete(res));
    }
    if (url.pathname.startsWith("/api/")) {
      const b = req.method === "POST" ? await body(req) : Object.fromEntries(url.searchParams);
      if (url.pathname === "/api/apps") return send(200, apps());
      if (!apps().includes(b.app)) return send(404, { error: "no such app" });
      if (b.view && !VIEWS.includes(b.view)) return send(404, { error: "no such view" });
      if (url.pathname === "/api/draw") return send(200, await draw(b.app, b.view));
      if (url.pathname === "/api/files") return send(200, filesOf(b.app));
      if (url.pathname === "/api/file" && filesOf(b.app).includes(b.file)) {
        if (req.method === "POST") fs.writeFileSync(path.join(APPS, b.app, b.file), String(b.text));
        return send(200, { text: read(b.app, b.file) });
      }
      if (req.method === "POST" && url.pathname === "/api/press" && onCore(b.app)) {
        const out = await core(b.app, { type: "press", name: b.name, values: b.values ?? {}, by: b.by === "agent" ? "agent" : "person" });
        // An agent pressed: the open page draws itself again and keeps what the person is typing.
        if (b.by === "agent") tell("pressed");
        return send(out.error ? 409 : 200, out);
      }
      if (req.method === "POST" && url.pathname === "/api/press") {
        const message = await press(b.app, b.view, b.name, b.values ?? {});
        return send(200, { message, ...(await draw(b.app, b.view)) });
      }
      if (req.method === "POST" && url.pathname === "/api/reset") { for (const v of VIEWS) states.delete(`${b.app}/${v}`); if (onCore(b.app)) { sessions.delete(b.app); fs.rmSync(dbOf(b.app), { force: true }); } return send(200, {}); }
      return send(404, { error: "not found" });
    }
    const file = path.join(here, "public", url.pathname === "/" ? "index.html" : path.basename(url.pathname));
    if (!fs.existsSync(file)) return send(404, { error: "not found" });
    res.writeHead(200, { "content-type": TYPES[path.extname(file)] ?? "text/plain", "cache-control": "no-store" });
    res.end(fs.readFileSync(file));
  } catch (e) { send(500, { error: e.message }); }
}).listen(PORT, "127.0.0.1", () => console.log(`Blocks lab: http://localhost:${PORT}`));

// Looks at file times instead of fs.watch, which goes silent on Linux after an editor replaces a file.
const tell = (what) => listeners.forEach((r) => r.write(`data: ${what}\n\n`));
const stamp = () => [path.join(here, "house.css"), ...apps().flatMap((a) => fs.readdirSync(path.join(APPS, a), { recursive: true }).map((f) => path.join(APPS, a, f)))]
  .map((f) => `${f}:${fs.statSync(f, { throwIfNoEntry: false })?.mtimeMs}`).join();
let last = stamp();
setInterval(() => {
  const now = stamp();
  if (now !== last) tell("changed");
  last = now;
}, 400);
