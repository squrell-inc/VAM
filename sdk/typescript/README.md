# @squrell/app-sdk

Backend SDK for VAM Apps. An App key is a secret that starts runs as the App's owner, so this
package refuses to load in a browser: call your own server, and let it use the SDK.

```ts
import { createClient } from "@squrell/app-sdk";

const vam = createClient({ baseUrl: process.env.VAM_URL!, appKey: process.env.VAM_APP_KEY!, appId: process.env.VAM_APP_ID! });

const { space } = await vam.space(hash(session.id));          // same ref, same Space
const run = await vam.startRun({ spaceId: space.spaceId, prompt: "Summarise my last order" });
for await (const ev of vam.follow(run.runId)) console.log(ev.eventType);
// or: const { state, answer } = await vam.wait(run.runId);
```

Calls: `space`, `getSpace`, `listSpaces`, `keepSpace`, `deleteSpace`, `usage`, `surface`, `startRun`, `getRun`,
`follow`, `wait`, and (with `ownerToken`) `pendingApprovals` and `decide`. These are the routes an
App key may reach; the client offers no others. Refusals are `VamError`; a 429 from an App quota is
a `QuotaError` with `reason` (`app_run_quota` or `app_space_rate`) and `retryAfterSeconds`.

`deleteSpace(id, { appData: "keep" | "delete" })` says what becomes of apps with data in that Space.
Without it such a Space is refused with an `AppDataError` (`errorCode` `app_data_choice_needed`). When
a delete stops half-way, the same error has `deletedPageIds` and `failedPageId`.

## Switches

The App's owner sets its switches: whether its runs may ask the user, ask a person, take
approvals, delegate, make pages, read memory, which tools they use and what the chat shows. A shared
App with nothing set runs as `answer` only. An App key can only narrow them; vamd refuses a wider
value with a 400 `VamError`, and a live task keeps the switches it started with (409).

```ts
// Read the App's switches (the owner sets them with `vam apps surface set`).
const { surface, isDefault } = await vam.surface();

// Narrow every run of this client...
const quiet = createClient({ ...config, surface: { ask_user: false, tools: "read_only" } });

// ...or one run; the narrower value wins per switch.
await quiet.startRun({ spaceId, prompt, surface: { show: ["markdown"] } });
```

Approvals go to the App owner. An App key cannot answer one, so `decide` takes the owner's token.
On a question the agent asked, `decide` with "reject" skips it: the run goes on without an answer.
`decide` only approves or rejects, so it cannot pick an option or send your own words.

The types come from `docs/api/openapi.yaml` (`npm run gen`); CI fails when they are stale.
Needs Node 22.18 or later. Develop with `npm ci && npm test`.
