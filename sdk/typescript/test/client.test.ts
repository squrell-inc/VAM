import assert from "node:assert/strict";
import { test } from "node:test";
import { AppDataError, createClient, LevelError, QuotaError, VamError } from "../src/index.ts";
import { toError } from "../src/errors.ts";
import { refuseInBrowser } from "../src/guard.ts";

type Call = { method: string; url: string; auth: string; body: unknown };

function fake(answers: Array<{ status: number; body?: unknown; headers?: Record<string, string> }>) {
  const calls: Call[] = [];
  const f = (async (url: string, init: RequestInit) => {
    const a = answers.shift();
    assert.ok(a, `unexpected call to ${url}`);
    calls.push({
      method: String(init.method),
      url: String(url),
      auth: String((init.headers as Record<string, string>)["authorization"]),
      body: init.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(a.body === undefined ? "" : JSON.stringify(a.body), {
      status: a.status,
      headers: a.headers ?? {},
    });
  }) as unknown as typeof fetch;
  return { f, calls };
}

const opts = (f: typeof fetch, extra: object = {}) => ({
  baseUrl: "https://vam.test/",
  appKey: "key-app",
  appId: "app_1",
  fetch: f,
  ...extra,
});

test("space() posts the ref and reports whether it was made", async () => {
  const { f, calls } = fake([
    { status: 201, body: { spaceId: "sp_1", keep: false, expiresAt: null, reapBlocked: false } },
    { status: 200, body: { spaceId: "sp_1", keep: false, expiresAt: null, reapBlocked: false } },
  ]);
  const c = createClient(opts(f));
  const first = await c.space("visitor-1");
  const again = await c.space("visitor-1");
  assert.equal(first.created, true);
  assert.equal(again.created, false);
  assert.equal(first.space.spaceId, again.space.spaceId);
  assert.equal(calls[0]?.url, "https://vam.test/v1/apps/app_1/spaces");
  assert.deepEqual(calls[0]?.body, { ref: "visitor-1" });
  assert.equal(calls[0]?.auth, "Bearer key-app");
});

test("startRun names the Space and no agent, and reads the run id", async () => {
  const { f, calls } = fake([
    { status: 202, body: { status: { runId: { urn: "urn:vam:run:h/o/r1" }, state: "RUN_STATE_PENDING" } } },
  ]);
  const run = await createClient(opts(f)).startRun({ spaceId: "sp_1", prompt: "hi" });
  assert.equal(run.runId, "urn:vam:run:h/o/r1");
  assert.equal(run.steered, false);
  const spec = (calls[0]?.body as { spec: Record<string, unknown> }).spec;
  assert.equal(spec["spaceId"], "sp_1");
  assert.equal("agentRef" in spec, false);
});

test("a message to a busy Space is reported as steered", async () => {
  const { f } = fake([{ status: 202, body: { status: { state: "RUN_STATE_RUNNING" }, inbox: { runId: "urn:vam:run:h/o/r1", seq: 3 } } }]);
  const run = await createClient(opts(f)).startRun({ spaceId: "sp_1", prompt: "again" });
  assert.equal(run.steered, true);
  assert.equal(run.runId, "urn:vam:run:h/o/r1");
});

test("follow yields each event once, in order, and ends after the terminal state", async () => {
  const run = (state: string) => ({ status: 200, body: { status: { state } } });
  const ev = (...seqs: number[]) => ({
    status: 200,
    body: { events: seqs.map((sequence) => ({ sequence, eventType: "E", payload: "{}" })) },
  });
  const { f, calls } = fake([
    run("RUN_STATE_RUNNING"), ev(1, 2),
    run("RUN_STATE_SUCCEEDED"), ev(1, 2, 3),
  ]);
  const seen: number[] = [];
  for await (const e of createClient(opts(f)).follow("urn:vam:run:h/o/r1", { pollMs: 1 })) {
    seen.push(Number(e.sequence));
  }
  assert.deepEqual(seen, [1, 2, 3]);
  assert.match(calls[3]?.url ?? "", /events\?after=2$/);
});

test("wait returns the final state and the agent's answer", async () => {
  const { f } = fake([
    { status: 200, body: { status: { state: "RUN_STATE_SUCCEEDED" } } },
    { status: 200, body: { events: [{ sequence: "4", eventType: "vam.v1.run.completed", payload: "{\"answer\":\"hi\"}" }] } },
    { status: 200, body: { status: { state: "RUN_STATE_SUCCEEDED" } } },
  ]);
  const done = await createClient(opts(f)).wait("urn:vam:run:h/o/r1", { pollMs: 1 });
  assert.deepEqual(done, { state: "RUN_STATE_SUCCEEDED", answer: "hi" });
});

test("a quota refusal is a QuotaError with the reason and delay", async () => {
  const { f } = fake([
    {
      status: 429,
      body: { code: "RESOURCE_EXHAUSTED", message: "app_space_rate: the App is over its limit of 1; try again in 42s", retryable: true },
    },
  ]);
  await assert.rejects(createClient(opts(f)).space("x"), (e: unknown) => {
    assert.ok(e instanceof QuotaError);
    assert.equal(e.reason, "app_space_rate");
    assert.equal(e.retryAfterSeconds, 42);
    assert.equal(e.retryable, true);
    return true;
  });
});

test("deleteSpace sends appData", async () => {
  const { f, calls } = fake([{ status: 200, body: {} }, { status: 200, body: {} }, { status: 200, body: {} }]);
  const c = createClient(opts(f));
  await c.deleteSpace("sp_1");
  await c.deleteSpace("sp_1", { appData: "keep" });
  await c.deleteSpace("sp_1", { appData: "delete" });
  const base = "https://vam.test/v1/apps/app_1/spaces/sp_1";
  assert.deepEqual(calls.map((c) => c.url), [base, `${base}?appData=keep`, `${base}?appData=delete`]);
  assert.ok(calls.every((c) => c.method === "DELETE"));
});

test("deleteSpace gives the apps of a failed delete", async () => {
  const { f } = fake([
    { status: 409, body: { code: "Aborted", errorCode: "app_data_choice_needed", message: "choose", apps: 1 } },
    {
      status: 503,
      body: {
        code: "Unavailable", errorCode: "app_data_not_saved", message: "no", retryable: true,
        reason: "disk_full", deletedPageIds: ["pg_a"], failedPageId: "pg_b",
      },
    },
  ]);
  const c = createClient(opts(f));
  await assert.rejects(c.deleteSpace("sp_1"), (e: unknown) => {
    assert.ok(e instanceof AppDataError);
    assert.equal(e.errorCode, "app_data_choice_needed");
    assert.deepEqual(e.deletedPageIds, []);
    return true;
  });
  await assert.rejects(c.deleteSpace("sp_1", { appData: "delete" }), (e: unknown) => {
    assert.ok(e instanceof AppDataError);
    assert.equal(e.status, 503);
    assert.equal(e.reason, "disk_full");
    assert.deepEqual(e.deletedPageIds, ["pg_a"]);
    assert.equal(e.failedPageId, "pg_b");
    return true;
  });
});

test("another refusal keeps status and code, and the key never shows in the message", async () => {
  const { f } = fake([{ status: 403, body: { code: "PERMISSION_DENIED", message: "an App key reaches only its own App" } }]);
  await assert.rejects(createClient(opts(f)).getSpace("sp_9"), (e: unknown) => {
    assert.ok(e instanceof VamError);
    assert.equal(e.status, 403);
    assert.equal(e.code, "PERMISSION_DENIED");
    assert.equal(JSON.stringify(e).includes("key-app"), false);
    return true;
  });
});

test("approvals use the owner token, never the App key", async () => {
  const { f, calls } = fake([
    {
      status: 200,
      body: {
        approvals: [
          { claims: { requestId: { urn: "urn:vam:approval:o/a1" }, runId: { urn: "urn:vam:run:h/o/r1" }, targetToolName: "write_file", approvalMessage: "ok?", requestedArgs: { path: "x" } } },
          { claims: { requestId: { urn: "urn:vam:approval:o/a2" }, runId: { urn: "urn:vam:run:h/o/other" }, targetToolName: "t" } },
        ],
      },
    },
    { status: 200, body: {} },
  ]);
  const c = createClient(opts(f, { ownerToken: "tok-owner" }));
  const pending = await c.pendingApprovals("urn:vam:run:h/o/r1");
  assert.equal(pending.length, 1);
  assert.equal(pending[0]?.tool, "write_file");
  await c.decide(pending[0]?.requestId ?? "", "approve");
  assert.equal(calls[0]?.auth, "Bearer tok-owner");
  assert.equal(calls[1]?.auth, "Bearer tok-owner");
  assert.equal((calls[1]?.body as { decision: string }).decision, "HITL_DECISION_APPROVED");
  assert.match(calls[1]?.url ?? "", /approvals\/urn%3Avam%3Aapproval%3Ao%2Fa1\/decide$/);
});

test("deciding without an owner token fails before any request", async () => {
  const { f, calls } = fake([]);
  await assert.rejects(createClient(opts(f)).decide("urn:vam:approval:o/a1", "approve"), /ownerToken/);
  assert.equal(calls.length, 0);
});

test("usage passes its filters", async () => {
  const { f, calls } = fake([{ status: 200, body: { appId: "app_1", spaces: [] } }]);
  await createClient(opts(f)).usage({ spaceId: "sp_1", since: 5 });
  assert.match(calls[0]?.url ?? "", /usage\?spaceId=sp_1&since=5$/);
});

test("the SDK refuses to load where a window exists", () => {
  assert.throws(() => refuseInBrowser({ window: {} }), /backend/);
  assert.throws(() => refuseInBrowser({ document: {} }), /backend/);
  assert.throws(() => refuseInBrowser({ importScripts: () => {} }), /backend/);
  assert.doesNotThrow(() => refuseInBrowser({}));
});

test("listSpaces follows the page token", async () => {
  const { f, calls } = fake([
    { status: 200, body: { spaces: [{ spaceId: "sp_1" }], nextPageToken: "t2" } },
    { status: 200, body: { spaces: [{ spaceId: "sp_2" }] } },
  ]);
  const all = await createClient(opts(f)).listSpaces();
  assert.deepEqual(all.map((s) => s.spaceId), ["sp_1", "sp_2"]);
  assert.match(calls[1]?.url ?? "", /pageToken=t2$/);
});

test("follow returns without throwing when aborted", async () => {
  const ac = new AbortController();
  ac.abort();
  const { f, calls } = fake([]);
  const seen: unknown[] = [];
  for await (const e of createClient(opts(f)).follow("urn:vam:run:h/o/r1", { signal: ac.signal })) seen.push(e);
  assert.equal(seen.length, 0);
  assert.equal(calls.length, 0);
});

test("follow stops with a timeout error when the deadline passes", async () => {
  const f = (async (_u: string, init: RequestInit) =>
    new Promise((_r, reject) => init.signal?.addEventListener("abort", () => reject(new Error("aborted"))))) as unknown as typeof fetch;
  const keepAlive = setInterval(() => {}, 1000); // a real stalled socket keeps the loop alive too
  try {
    await assert.rejects(
      (async () => {
        for await (const _ of createClient(opts(f)).follow("urn:vam:run:h/o/r1", { timeoutMs: 30 })) {
          // none
        }
      })(),
      /timed out/,
    );
  } finally {
    clearInterval(keepAlive);
  }
});

test("a refused level is a LevelError", () => {
  const press = { code: "PermissionDenied", message: "you may look", errorCode: "level_too_low" };
  const share = { code: "InvalidArgument", message: "level_not_allowed: look or use" };
  const pick = { code: "PermissionDenied", message: "not yours", errorCode: "approvers_only" };
  for (const [status, body, errorCode] of [
    [403, press, "level_too_low"],
    [403, pick, "approvers_only"],
    [400, share, "level_not_allowed"],
  ] as const) {
    const e = toError(status, JSON.stringify(body), null);
    assert.ok(e instanceof LevelError);
    assert.equal(e.errorCode, errorCode);
  }
});
