import { clientFromEnv, say } from "./env.mjs";

const c = clientFromEnv();
const first = await c.space("sdk-1");
say(`space created ${first.created ? "sdk-1" : "no"}`);
const again = await c.space("sdk-1");
if (!again.created && again.space.spaceId === first.space.spaceId) say("same space on replay");

const run = await c.startRun({ spaceId: first.space.spaceId, prompt: `e2e-step:ask hello ${process.env.VAM_MOCK_SCRIPT ?? ""}`, model: process.env.VAM_MODEL });
let count = 0;
let last = 0;
for await (const ev of c.follow(run.runId, { pollMs: 100, timeoutMs: 45000 })) {
  count += 1;
  if (Number(ev.sequence) <= last) throw new Error("events out of order or repeated");
  last = Number(ev.sequence);
}
const state = (await c.getRun(run.runId)).state;
say(`run ${state.replace("RUN_STATE_", "")}`);
if (count > 0) say("events followed");
