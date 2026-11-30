import { VamError } from "../src/index.ts";
import { clientFromEnv, say } from "./env.mjs";

const c = clientFromEnv();
const { space } = await c.space("sdk-approve");
const run = await c.startRun({ spaceId: space.spaceId, prompt: `e2e-step:ask Write the note ${process.env.VAM_MOCK_SCRIPT ?? ""}`, model: process.env.VAM_MODEL });

let pending = [];
for (let i = 0; i < 100 && pending.length === 0; i++) {
  pending = await c.pendingApprovals(run.runId);
  if (pending.length === 0) await new Promise((r) => setTimeout(r, 200));
}
const approval = pending[0];
if (!approval) {
  const r = await fetch(`${process.env.VAM_URL}/v1/approvals`, { headers: { authorization: `Bearer ${process.env.VAM_OWNER_TOKEN}` } });
  throw new Error(`no approval appeared for ${run.runId} (state ${(await c.getRun(run.runId)).state}): ${(await r.text()).slice(0, 500)}`);
}
say(`approval pending ${approval.tool}`);

// The App key itself must not decide: approvals go to the owner.
const appOnly = (await import("../src/index.ts")).createClient({
  baseUrl: process.env.VAM_URL,
  appKey: process.env.VAM_APP_KEY,
  appId: process.env.VAM_APP_ID,
  ownerToken: process.env.VAM_APP_KEY,
});
try {
  await appOnly.decide(approval.requestId, "approve");
  throw new Error("an App key decided an approval");
} catch (e) {
  if (!(e instanceof VamError) || e.status !== 403) throw e;
  say("app key refused 403");
}

await c.decide(approval.requestId, "approve");
say("decided by owner");
let toolDone = false;
for await (const ev of c.follow(run.runId, { pollMs: 100, timeoutMs: 45000 })) {
  if (/TOOL.*COMPLETED/i.test(ev.eventType ?? "") && String(ev.payload).includes("write_file")) toolDone = true;
}
const state = (await c.getRun(run.runId)).state;
say(`run ${state.replace("RUN_STATE_", "")}`);
if (toolDone) say("tool completed write_file");
