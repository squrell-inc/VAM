---
title: Build on an App from TypeScript
description: Give your own product's users an agent, one Space each, from a backend that holds an App key.
status: shipped
proves:
  - deleting-a-workspace-with-app-data-needs-a-choice
  - the-sdk-creates-a-space-runs-and-follows-events
  - the-sdk-answers-an-approval-and-the-run-resumes
  - the-sdk-reads-a-spaces-usage-and-expiry
  - the-example-app-gives-two-visitors-two-private-spaces
  - an-app-approval-reaches-the-app-owner
  - an-app-key-cannot-open-another-apps-space
  - an-app-limit-denies-a-tool-its-owner-may-use
  - an-idle-shared-space-is-reaped-within-its-ttl
  - a-kept-space-is-never-reaped
  - deleting-a-space-erases-it-at-once
  - an-app-over-its-space-rate-is-refused-with-a-typed-reason
  - an-app-reports-runs-tokens-and-cost-per-space
  - a-shared-app-run-cannot-reach-personal-memory
  - app-memory-is-off-by-default-and-read-only-when-on
---

An **App** lets a product you build use one of your agents for its own customers. Your backend
holds an **App key**, makes one **Space** per customer, and starts runs in it. This page shows
the calls with the TypeScript SDK (`@squrell/app-sdk`, in `sdk/typescript` of the repository) and what
limits apply.

The SDK is for backends. It throws when it loads where a browser's `window` exists, because the
App key can start runs as the App's owner. Your page calls your server; your server calls VAM.

## Set up the App

You need a released agent version and the `vam` CLI signed in as its owner.

```sh
vam apps create support --agent urn:vam:agent:local.vam.dev/acme/support --version 1.0.0
vam apps keys issue app_01 --name support-backend      # prints the secret once
```

Keep the secret in your backend's environment. `vam apps keys list app_01` shows names and
state, never secrets. A key can be narrowed with `--capability`: `runs:start`, `spaces:create` and
`spaces:read` are the only things an App key can hold.

## Create a Space, run, follow

```ts
import { createClient } from "@squrell/app-sdk";

const vam = createClient({
  baseUrl: process.env.VAM_URL!,
  appKey: process.env.VAM_APP_KEY!,
  appId: process.env.VAM_APP_ID!,
});

const { space } = await vam.space(customerRef);      // same ref, same Space; made on first use
const run = await vam.startRun({ spaceId: space.spaceId, prompt: "Summarise my last order" });
const { state, answer } = await vam.wait(run.runId);  // or: for await (const ev of vam.follow(run.runId))
```

- **A ref is yours to choose.** Hash your own customer or session id into it. VAM does not return
  the ref in any response, so a Space id does not name a customer.
- **The App chooses the agent.** `startRun` names a Space and nothing else; the run uses the
  App's agent at its pinned version. `vam apps pin app_01 1.1.0` moves every Space to a new
  version at its next run.
- **`follow` polls** `GET /v1/runs/{id}/events?after=` and yields each event once, in order,
  until the run ends. `wait` follows to the end and returns the final state and the agent's
  answer.

The example in `examples/app-sdk` is a small web backend that does this for each visitor session.
Two sessions get two Spaces, and a visitor who names another visitor's Space id is turned away.

## One task at a time in a Space

A Space runs one task at a time. If you send a message while a run is live in the Space, it joins
that run at its next turn (`startRun` returns `steered: true`) instead of starting a second one.
Run background jobs, such as a nightly report, in their own Space, not in a customer's chat Space.

## Approvals go to the App owner

A run of an App belongs to the App's owner, and so do its approvals. An App key cannot list or
answer them. Your customers cannot approve anything in this version, so use agents whose tools
need no approval for customer-facing Apps. When a tool does need one, the run waits for the owner,
who can answer in Squrell or from your backend with the owner's own token:

```ts
const vam = createClient({ /* ... */ ownerToken: process.env.VAM_OWNER_TOKEN });
const [approval] = await vam.pendingApprovals(run.runId);
await vam.decide(approval.requestId, "approve");
```

The App acts as its owner. It reads data through its own secrets and connected accounts, never
as the customer, so point it at data that every customer may see, or at your own API.

## Memory in an App

A run of an App never reads or saves anyone's personal memory or [About you](/hosted/memory/#about-you) list. It can use Space memory only when the [memory broker](/hosted/memory/)'s rules set `shared_app_memory: true` and the App's `memory` switch allows it; the switch is off until the owner sets it. With the switch off the run gets no pinned facts either.

## Limits

| Limit | What it does | How to change it |
| --- | --- | --- |
| App limit | A `forbid` policy that takes tools, files or egress hosts away from the App's runs. It never adds authority. | `vam apps limit set` |
| Retention | An idle Space is deleted (or emptied, if it has a page app with data) after the App's `idle_ttl` (0 to 30 days; 30 by default for a shared App), or kept. A Space with a live or waiting run is never deleted. | `vam apps retention set`; `keepSpace` for one Space |
| Run cap | At most 10 runs at once per App by default. A new run over the cap is refused with 429 `app_run_quota`; try again after the delay. It is a soft cap: runs started at the same instant can pass it by a few. | `vam apps quota set` |
| Space rate | At most 30 new Spaces a minute per App by default. Asking again for a known ref never counts. | `vam apps quota set` |

A refusal over a quota is HTTP 429. In the SDK it is a `QuotaError` with `reason`
(`app_run_quota` or `app_space_rate`) and `retryAfterSeconds`; wait that long and try again.

`getSpace` shows `expiresAt` (when the Space may be deleted, or `null`) and `keep`. `deleteSpace`
erases a Space and its workspace at once; it is refused while a run is live on it. If the Space has
page apps with data, pass `{ appData: "keep" }` or `{ appData: "delete" }`; without it the call is
refused with an `AppDataError`. See [What "deleted" means](/storage/deleting-app-data/).

```ts
await vam.keepSpace(space.spaceId);         // never expires
const usage = await vam.usage();            // runs, tokens and spend per Space
```

VAM sets no per-customer cap. Read `usage()` and cap your own customers.

## What an App key can reach

An App key reaches only its own App's routes: its Spaces, its usage, and runs started in its Spaces.
Every other route answers 403, including the owner's other agents and keys. A Space of another App
answers 404. Apart from `pendingApprovals` and `decide`, which use the owner's token, the SDK offers only the calls an App key may make.
