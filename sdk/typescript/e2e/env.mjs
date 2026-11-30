// What the e2e runner's `node-script` step hands a script: vamd's address, the App's key and id,
// and (for approvals) the owner's token. The runner's CA arrives as NODE_EXTRA_CA_CERTS.
import { createClient } from "../src/index.ts";

export function clientFromEnv() {
  const need = (name) => {
    const v = process.env[name];
    if (!v) throw new Error(`${name} is not set (the e2e runner sets it)`);
    return v;
  };
  return createClient({
    baseUrl: need("VAM_URL"),
    appKey: need("VAM_APP_KEY"),
    appId: need("VAM_APP_ID"),
    ownerToken: process.env.VAM_OWNER_TOKEN,
  });
}

export function say(line) {
  console.log(line);
}
