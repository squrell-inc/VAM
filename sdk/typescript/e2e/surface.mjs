// AS3: a client narrows the App's switches for its runs, reads the App's switches, and a wider
// value comes back as a VamError with vamd's status and message.
import { createClient, VamError } from "../src/index.ts";
import { say } from "./env.mjs";

const base = { baseUrl: process.env.VAM_URL, appKey: process.env.VAM_APP_KEY, appId: process.env.VAM_APP_ID };
const c = createClient({ ...base, surface: { ask_user: false } });

const rec = await c.surface();
say(`switches ${rec.surface.preset} seq ${rec.seq}`);

const { space } = await c.space("sdk-switches");
const prompt = `e2e-step:ask hello ${process.env.VAM_MOCK_SCRIPT ?? ""}`;
const run = await c.startRun({ spaceId: space.spaceId, prompt, model: process.env.VAM_MODEL, surface: { make: false } });
const done = await c.wait(run.runId, { pollMs: 100, timeoutMs: 45000 });
say(`narrowed run ${done.state.replace("RUN_STATE_", "")}`);

try {
  await c.startRun({ spaceId: space.spaceId, prompt, model: process.env.VAM_MODEL, surface: { delegate: true } });
  say("wider run was accepted");
} catch (e) {
  if (e instanceof VamError) say(`wider run refused ${e.status}: ${e.message}`);
  else throw e;
}
