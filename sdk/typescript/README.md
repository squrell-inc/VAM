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

Calls: `space`, `getSpace`, `listSpaces`, `keepSpace`, `deleteSpace`, `usage`, `startRun`, `getRun`,
`follow`, `wait`, and (with `ownerToken`) `pendingApprovals` and `decide`. These are the routes an
App key may reach; the client offers no others. Refusals are `VamError`; a 429 from an App quota is
a `QuotaError` with `reason` (`app_run_quota` or `app_space_rate`) and `retryAfterSeconds`.

Approvals go to the App owner. An App key cannot answer one, so `decide` takes the owner's token.

The types come from `docs/api/openapi.yaml` (`npm run gen`); CI fails when they are stale.
Needs Node 22.18 or later. Develop with `npm ci && npm test`.
