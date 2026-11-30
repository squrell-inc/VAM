// Run by the e2e runner's `node-script` step: starts the example backend with the App key, plays
// two visitors against it, and checks that each has a private Space.
import { spawn } from "node:child_process";
import { mkdirSync, symlinkSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const app = join(here, "..");
const sdk = join(app, "..", "..", "sdk", "typescript");
// What `npm install` does for a `file:` dependency, without needing npm or a network.
const link = join(app, "node_modules", "@squrell", "app-sdk");
if (!existsSync(link)) {
  mkdirSync(dirname(link), { recursive: true });
  symlinkSync(sdk, link, "dir");
}

const server = spawn(process.execPath, ["--conditions=source", "server.ts"], {
  cwd: app,
  env: { PATH: process.env.PATH, PORT: "0", VAM_URL: process.env.VAM_URL, VAM_APP_KEY: process.env.VAM_APP_KEY, VAM_APP_ID: process.env.VAM_APP_ID, VAM_MODEL: process.env.VAM_MODEL, NODE_EXTRA_CA_CERTS: process.env.NODE_EXTRA_CA_CERTS },
  stdio: ["ignore", "pipe", "pipe"],
});
server.stderr.on("data", (d) => process.stderr.write(d));
const port = await new Promise((resolve, reject) => {
  server.once("exit", (c) => reject(new Error(`the example backend exited with ${c}`)));
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    const m = /listening (\d+)/.exec(buf);
    if (m) resolve(Number(m[1]));
  });
});

async function visitor(name) {
  let cookie = "";
  const call = async (method, path, body) => {
    const r = await fetch(`http://127.0.0.1:${port}${path}`, { method, headers: { "content-type": "application/json", ...(cookie ? { cookie } : {}) }, body: body ? JSON.stringify(body) : undefined });
    const set = r.headers.get("set-cookie");
    if (set) cookie = set.split(";")[0];
    return { status: r.status, json: await r.json() };
  };
  await call("GET", "/").catch(() => {});
  return { name, call };
}

try {
  const a = await visitor("a");
  const b = await visitor("b");
  const prompt = `e2e-step:ask hello ${process.env.VAM_MOCK_SCRIPT ?? ""}`;
  const ra = await a.call("POST", "/chat", { message: prompt });
  const rb = await b.call("POST", "/chat", { message: prompt });
  if (ra.status === 200 && ra.json.reply) console.log("visitor a replied");
  if (rb.status === 200 && rb.json.reply) console.log("visitor b replied");
  if (ra.json.spaceId && rb.json.spaceId && ra.json.spaceId !== rb.json.spaceId) console.log("spaces differ");
  // B names A's Space in the request body and in a read: both must stay on B's own Space.
  const forged = await b.call("POST", "/chat", { message: prompt, spaceId: ra.json.spaceId });
  const peek = await b.call("GET", `/space/${ra.json.spaceId}`);
  if (forged.json.spaceId === rb.json.spaceId && peek.status === 404) console.log("visitor b cannot read a");
  // A second message from A lands in A's same Space.
  const again = await a.call("POST", "/chat", { message: prompt });
  if (again.json.spaceId === ra.json.spaceId) console.log("a keeps one space");
} finally {
  server.kill();
}
