# App SDK example

A small web backend for a VAM App. Each visitor gets a Space of their own, found by a hash of
their session cookie, and the App key stays in the backend.

```sh
cd examples/app-sdk
(cd ../../sdk/typescript && npm ci && npm run build)   # inside this repo; elsewhere: npm i @squrell/app-sdk
npm install                      # links ../../sdk/typescript here
VAM_URL=https://localhost:8443 VAM_APP_ID=app_... VAM_APP_KEY=... node server.ts
```

Make the App and its key with `vam apps create` and `vam apps keys issue`, then open
`http://127.0.0.1:3000`. Needs Node 22.18 or later.

What it shows:

- **One Space per visitor.** `refFor(sid)` hashes the session id into a ref; `vam.space(ref)`
  returns the same Space every time and makes it the first time.
- **The page never names a Space.** `/chat` ignores any `spaceId` in the request, and `/space/:id`
  answers 404 for a Space that is not the visitor's own.
- **Sessions are signed.** A cookie this server did not sign starts a new session, and a request
  with no session never creates a Space on `/space/:id`. Set `SESSION_SECRET` to keep sessions
  across restarts, and `NODE_ENV=production` behind HTTPS to mark the cookie `Secure`.
- **Quotas are a 429.** A `QuotaError` from the SDK becomes `429` with `Retry-After`.
- **A busy Space takes the message into its live task.** One task runs per Space at a time;
  run background jobs in their own Space.
- **Approvals go to the App owner**, so an agent that needs one waits for the owner, not for the
  visitor. Use read-only agents for visitor-facing Apps.

`e2e/two-visitors.mjs` runs this against a process-mode vamd in the scenario
`the-example-app-gives-two-visitors-two-private-spaces`.
