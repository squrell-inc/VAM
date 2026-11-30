import { clientFromEnv, say } from "./env.mjs";

const c = clientFromEnv();
const { space } = await c.space("sdk-u");
if (typeof space.expiresAt === "number") say("expiresAt set");
const kept = await c.keepSpace(space.spaceId, true);
say(`keep ${kept.keep}`);
const after = await c.getSpace(space.spaceId);
if (after.expiresAt === null) say("expiresAt cleared");

const run = await c.startRun({ spaceId: space.spaceId, prompt: `e2e-step:ask hi ${process.env.VAM_MOCK_SCRIPT ?? ""}`, model: process.env.VAM_MODEL });
await c.wait(run.runId, { pollMs: 100, timeoutMs: 45000 });
const usage = await c.usage();
if (usage.spaces.some((s) => s.spaceId === space.spaceId && s.runs >= 1)) say("usage lists sdk-u");
