// Looks whether yap's staging environment at WorkOS is set up, and keeps its client ID.
//   node community-api/dev/staging.mjs [client_…]
// It asks only what every sign-in asks in the open, so it needs no key. It can't see the
// sign-out address or the ways to sign in: those show in the first real sign-in.
import { createHash, randomBytes } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { here } from "./wrangler.mjs";

const file = join(here, "dev", "staging.json");
const callback = "http://127.0.0.1:8798/v1/auth/callback";
const api = "https://api.workos.com";

function stop(why) {
  console.error(why);
  process.exit(1);
}

const client = process.argv[2] ?? JSON.parse(readFileSync(file, "utf8")).client;
if (!client) stop("Give it the client ID: node community-api/dev/staging.mjs client_…");
// Not repeated here: what was pasted may be a key.
if (!/^client_[0-9A-Za-z]{10,64}$/.test(client)) stop("That is not a client ID. It starts with client_ and is on the application's page. Never use a key (sk_…) here.");

const found = await fetch(`${api}/user_management/${client}/.well-known/openid-configuration`);
if (found.status === 404) stop("WorkOS doesn't know this client ID.");
if (!found.ok) stop(`WorkOS answered ${found.status}. Try again later.`);

const address = new URL("/user_management/authorize", api);
address.search = new URLSearchParams({
  client_id: client,
  redirect_uri: callback,
  response_type: "code",
  provider: "authkit",
  state: "check",
  code_challenge: createHash("sha256").update(randomBytes(32).toString("base64url")).digest("base64url"),
  code_challenge_method: "S256",
}).toString();
const answer = await fetch(address, { redirect: "manual" });
const to = answer.headers.get("location") ?? "";
if (to.includes("redirect-uri-invalid")) stop(`The redirect address is missing. Add exactly this one:\n  ${callback}`);
if (answer.status !== 302 || !to || new URL(to).hostname === "error.workos.com") stop(`WorkOS refuses this sign-in (${answer.status}): ${to.split("?")[0]}`);

writeFileSync(file, `${JSON.stringify({ client })}\n`);
console.log(`Ready: ${new URL(to).hostname} takes yap's sign-in. Next: pwsh bench/community-demo.ps1 -Staging`);
