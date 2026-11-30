// A small web backend for a VAM App. Each visitor gets a Space of their own, found by a hash of
// their session; the App key stays in this process and never reaches the page.
//
//   VAM_URL=https://vam.example.com VAM_APP_ID=app_... VAM_APP_KEY=... node server.ts
import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { fileURLToPath } from "node:url";
import { QuotaError, createClient, type AppClient } from "@squrell/app-sdk";

const COOKIE = "sid";

// Session ids are signed, so a cookie this server did not issue is a new session, not a chosen one.
const SECRET = process.env["SESSION_SECRET"] ?? randomBytes(32).toString("hex");
const sign = (sid: string): string => createHmac("sha256", SECRET).update(sid).digest("hex").slice(0, 32);

/** The visitor's session id from a cookie this server signed, or a new one to set. */
function session(req: IncomingMessage): { sid: string; cookie: string; fresh: boolean } {
  const m = /(?:^|;\s*)sid=([0-9a-f]{32})\.([0-9a-f]{32})/.exec(req.headers.cookie ?? "");
  if (m?.[1] && m[2]) {
    const want = Buffer.from(sign(m[1]));
    const got = Buffer.from(m[2]);
    if (want.length === got.length && timingSafeEqual(want, got)) return { sid: m[1], cookie: `${m[1]}.${m[2]}`, fresh: false };
  }
  const sid = randomBytes(16).toString("hex");
  return { sid, cookie: `${sid}.${sign(sid)}`, fresh: true };
}

/** The Space ref for a session: stable, and it does not reveal the session id. */
export function refFor(sid: string): string {
  return `visitor-${createHash("sha256").update(sid).digest("hex").slice(0, 32)}`;
}

async function readJson(req: IncomingMessage): Promise<Record<string, unknown>> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const c of req) {
    size += (c as Buffer).length;
    if (size > 16_384) throw new Error("body too large");
    chunks.push(c as Buffer);
  }
  return chunks.length ? (JSON.parse(Buffer.concat(chunks).toString()) as Record<string, unknown>) : {};
}

function send(res: ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}): void {
  res.writeHead(status, { "content-type": "application/json", ...headers });
  res.end(JSON.stringify(body));
}

export function makeServer(vam: AppClient) {
  return createServer(async (req, res) => {
    try {
      const { sid, cookie: signed, fresh } = session(req);
      const secure = process.env["NODE_ENV"] === "production" ? "; Secure" : "";
      const cookie = fresh ? { "set-cookie": `${COOKIE}=${signed}; HttpOnly; SameSite=Strict; Path=/${secure}` } : {};
      if (req.method === "GET" && req.url === "/") {
        const page = await readFile(fileURLToPath(new URL("public/index.html", import.meta.url)));
        res.writeHead(200, { "content-type": "text/html", ...cookie });
        return void res.end(page);
      }
      if (req.method === "POST" && req.url === "/chat") {
        const body = await readJson(req);
        if (typeof body["message"] !== "string" || body["message"].trim() === "") {
          return send(res, 400, { error: "message is required" }, cookie);
        }
        // Whatever the page sends, the Space comes from the session, never from the request.
        const { space } = await vam.space(refFor(sid));
        const run = await vam.startRun({ spaceId: space.spaceId, prompt: body["message"], ...(process.env["VAM_MODEL"] ? { model: process.env["VAM_MODEL"] } : {}) });
        const done = await vam.wait(run.runId, { timeoutMs: 120_000 });
        return send(res, 200, { reply: done.answer ?? "", state: done.state, spaceId: space.spaceId }, cookie);
      }
      const m = /^\/space\/([a-z0-9_]+)$/.exec(req.url ?? "");
      if (req.method === "GET" && m?.[1]) {
        // A visitor may read only their own Space; anyone else's looks like no Space at all. A
        // request with no session of ours has no Space, and must not make one.
        if (fresh) return send(res, 404, { error: "no such space" }, cookie);
        const own = (await vam.space(refFor(sid))).space;
        if (own.spaceId !== m[1]) return send(res, 404, { error: "no such space" }, cookie);
        return send(res, 200, { spaceId: own.spaceId, expiresAt: own.expiresAt }, cookie);
      }
      send(res, 404, { error: "not found" }, cookie);
    } catch (e) {
      if (e instanceof QuotaError) {
        return send(res, 429, { error: "busy, try again soon" }, { "retry-after": String(e.retryAfterSeconds ?? 30) });
      }
      console.error("request failed:", e instanceof Error ? e.message : e);
      send(res, 500, { error: "something went wrong" });
    }
  });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const need = (n: string): string => {
    const v = process.env[n];
    if (!v) throw new Error(`${n} is not set`);
    return v;
  };
  const vam = createClient({ baseUrl: need("VAM_URL"), appKey: need("VAM_APP_KEY"), appId: need("VAM_APP_ID") });
  const server = makeServer(vam);
  server.listen(Number(process.env["PORT"] ?? 3000), "127.0.0.1", () => {
    const addr = server.address();
    console.log(`listening ${typeof addr === "object" && addr ? addr.port : addr}`);
  });
}
