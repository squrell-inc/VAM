import assert from "node:assert/strict";
import { test } from "node:test";
import { createClient, mergeSurface, VamError } from "../src/index.ts";

type Call = { method: string; url: string; auth: string; body: unknown };

function fake(answers: Array<{ status: number; body?: unknown }>) {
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
    return new Response(a.body === undefined ? "" : JSON.stringify(a.body), { status: a.status });
  }) as unknown as typeof fetch;
  return { f, calls };
}

const started = { status: 202, body: { status: { runId: { urn: "urn:vam:run:h/o/r1" }, state: "RUN_STATE_PENDING" } } };
const opts = (f: typeof fetch, extra: object = {}) => ({ baseUrl: "https://vam.test", appKey: "key-app", appId: "app_1", fetch: f, ...extra });
const inputsOf = (c: Call | undefined) => (c?.body as { spec: { inputs: Record<string, unknown> } }).spec.inputs;

test("startRun sends no surface by default", async () => {
  const { f, calls } = fake([started]);
  await createClient(opts(f)).startRun({ spaceId: "sp_1", prompt: "hi" });
  assert.equal("surface" in inputsOf(calls[0]), false);
});

test("startRun merges surface narrowings", async () => {
  const { f, calls } = fake([started, started]);
  const c = createClient(
    opts(f, { surface: { ask_user: true, delegate: false, approvals: "owner", memory: "read", tools: ["kb.search", "kb.read"], show: ["markdown", "cards"] } }),
  );
  await c.startRun({
    spaceId: "sp_1",
    prompt: "hi",
    surface: { ask_user: false, delegate: true, approvals: "deny", memory: "off", tools: ["kb.read", "kb.write"], show: ["markdown"] },
  });
  assert.deepEqual(inputsOf(calls[0])["surface"], {
    ask_user: false,
    delegate: false,
    approvals: "deny",
    memory: "off",
    tools: ["kb.read"],
    show: ["markdown"],
  });
  // The client's default alone is sent as it is.
  await c.startRun({ spaceId: "sp_1", prompt: "again" });
  assert.equal((inputsOf(calls[1])["surface"] as { delegate: boolean }).delegate, false);
});

test("mergeSurface keeps the narrower memory", () => {
  assert.deepEqual(mergeSurface({ memory: "read_write" }, { memory: "read" }), { memory: "read" });
  assert.deepEqual(mergeSurface({ memory: "off" }, { memory: "read_write" }), { memory: "off" });
});

test("mergeSurface keeps a restriction when the override is undefined", () => {
  assert.deepEqual(mergeSurface({ delegate: false }, { delegate: undefined }), { delegate: false });
});

test("mergeSurface ranks tools and refuses a list against read_only", () => {
  assert.deepEqual(mergeSurface({ tools: "all" }, { tools: "read_only" }), { tools: "read_only" });
  assert.deepEqual(mergeSurface({ tools: "all" }, { tools: ["a"] }), { tools: ["a"] });
  assert.throws(() => mergeSurface({ tools: "read_only" }, { tools: ["write_file"] }), /read_only/);
  assert.throws(() => mergeSurface({ tools: ["a"] }, { tools: "read_only" }), /read_only/);
  assert.deepEqual(mergeSurface({ tools: "read_only" }, { make: false }), { tools: "read_only", make: false });
  assert.equal(mergeSurface(undefined, {}), undefined);
  assert.equal(mergeSurface({}, undefined), undefined);
});

test("surface() reads the App switches", async () => {
  const record = {
    surface: { preset: "answer", ask_user: false, ask_person: false, approvals: "deny", delegate: false, make: false, memory: "off", tools: "read_only", show: ["markdown"] },
    appId: "app_1",
    digest: "sha256:abc",
    seq: 0,
    isDefault: true,
  };
  const { f, calls } = fake([{ status: 200, body: record }]);
  const got = await createClient(opts(f)).surface();
  assert.deepEqual(got, record);
  assert.equal(calls[0]?.method, "GET");
  assert.equal(calls[0]?.url, "https://vam.test/v1/apps/app_1/surface");
  assert.equal(calls[0]?.auth, "Bearer key-app");
});

test("a refused surface throws VamError with vamd's status and message", async () => {
  const { f } = fake([
    { status: 400, body: { code: "InvalidContract", message: "surface.delegate can only narrow the App's setting", retryable: false } },
    { status: 409, body: { code: "Conflict", message: "a live task keeps its switches", retryable: false } },
  ]);
  const c = createClient(opts(f));
  for (const [status, message] of [[400, "surface.delegate can only narrow the App's setting"], [409, "a live task keeps its switches"]] as const) {
    await assert.rejects(c.startRun({ spaceId: "sp_1", prompt: "hi", surface: { delegate: true } }), (e: unknown) => {
      assert.ok(e instanceof VamError);
      assert.equal(e.status, status);
      assert.equal(e.message, message);
      return true;
    });
  }
});
