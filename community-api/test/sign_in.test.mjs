import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { userOf } from "../dev/workos.mjs";
import { chain, hash, stage } from "./stage.mjs";

// The second one has the secrets the service has online.
let it, online;
before(async () => {
  [it, online] = await Promise.all([
    stage(),
    stage({ vars: { WORKOS_API_KEY: "sk_test_local", WORKOS_WEBHOOK_SECRET: "whsec_local" } }),
  ]);
});
after(() => {
  it?.close();
  online?.close();
});

const session = (code, verifier) => it.ask("POST /v1/session", { body: { code, verifier } });

test("signing in goes through the browser and ends in the app", async () => {
  const { to, verifier, state, cookie } = await it.browse("ann@example.com");
  assert.equal(to.origin, "http://127.0.0.1:45678");
  assert.equal(to.searchParams.get("state"), state);
  assert.match(cookie, /HttpOnly; SameSite=Lax/);
  // AuthKit's own page is asked for, and PKCE does without a secret.
  const asked = it.provider.asked.at(-1);
  assert.deepEqual([asked.provider, asked.code_challenge_method], ["authkit", "S256"]);
  assert(!("client_secret" in it.provider.traded.at(-1)));
  assert.notEqual(asked.state, state);

  const code = to.searchParams.get("code");
  const { status, body } = await session(code, verifier);
  assert.equal(status, 200);
  assert.equal(body.handle, null);
  assert.equal((await it.ask("GET /v1/me", { token: body.token })).body.handle, null);

  // Neither the token, nor the code, nor an email is kept.
  const kept = JSON.stringify(["accounts", "sessions", "codes", "logins", "audit"].map((table) => it.all(`SELECT * FROM ${table}`)));
  for (const secret of [body.token, code, "ann@example.com", "example.com"]) assert(!kept.includes(secret), secret);
  assert(kept.includes(hash(body.token)) && kept.includes(userOf("ann@example.com")));
});

test("a code is good once, for the app that began, and not for long", async () => {
  const first = await it.browse("bea");
  const code = first.to.searchParams.get("code");
  assert.equal((await session(code, hash("another"))).status, 401);
  // Someone who guessed used it up.
  assert.equal((await session(code, first.verifier)).status, 401);

  const again = await it.browse("bea");
  assert.equal((await session(again.to.searchParams.get("code"), again.verifier)).status, 200);
  assert.equal((await session(again.to.searchParams.get("code"), again.verifier)).status, 401);

  const late = await it.browse("bea");
  it.run("UPDATE codes SET expires_at = 1");
  assert.equal((await session(late.to.searchParams.get("code"), late.verifier)).status, 401);
  for (const body of [{}, { code: 1, verifier: 2 }, { code: "x", verifier: "y" }, "nonsense"]) {
    assert.equal((await it.ask("POST /v1/session", { body })).status, 401);
  }
});

test("only the browser that went to the provider may come back, once", async () => {
  const other = await it.browse("cat", { cookies: false });
  assert.equal(other.status, 400);
  assert.equal(other.to, null);
  const { callback, headers, status } = await it.browse("cat");
  assert.equal(status, 302);
  assert.equal((await it.ask(callback, { headers })).status, 400);
  assert.equal((await it.ask("GET /v1/auth/callback?code=x&state=y")).status, 400);
});

test("the browser is only ever sent back to this PC", async () => {
  const good = { challenge: hash("a"), state: hash("b"), port: "45678" };
  for (const bad of [
    { port: "80" },
    { port: "45678@example.com" },
    { port: "99999" },
    { port: "" },
    { state: "x\r\nLocation: https://example.com" },
    { challenge: "short" },
  ]) {
    const asked = await it.ask(`GET /v1/auth/start?${new URLSearchParams({ ...good, ...bad })}`);
    assert.equal(asked.status, 400, JSON.stringify(bad));
  }
  const more = await it.ask(`GET /v1/auth/start?${new URLSearchParams({ ...good, redirect_uri: "https://example.com" })}`);
  const back = new URL(more.headers.get("Location")).searchParams.get("redirect_uri");
  assert.equal(back, `${it.url}/v1/auth/callback`);
});

test("a token that isn't right signs nobody in", async () => {
  const people = () => it.get("SELECT count(*) AS n FROM accounts").n;
  const before = people();
  for (const spoil of ["client", "issuer", "late", "early", "user", "nobody", "session", "signature", "key", "unsigned"]) {
    it.provider.spoil = spoil;
    const { to } = await it.browse("dan");
    assert.equal(to.searchParams.get("code"), null, spoil);
    assert.equal(to.searchParams.get("error"), "failed", spoil);
  }
  // Someone at the dashboard being dan, and dan who thought better of it.
  it.provider.spoil = "impersonated";
  assert.equal((await it.browse("dan")).to.searchParams.get("error"), "refused");
  it.provider.spoil = undefined;
  assert.equal((await it.browse(null)).to.searchParams.get("error"), "refused");
  assert.equal(people(), before);
});

test("without WorkOS the browser goes back to the app, which stops waiting", async () => {
  const alone = await stage({ vars: { WORKOS_API: "http://127.0.0.1:9" } });
  try {
    const { to, status } = await alone.browse("dan");
    assert.equal(status, 302);
    assert.equal(to.origin, "http://127.0.0.1:45678");
    assert.equal(to.searchParams.get("error"), "failed");
    assert.equal((await alone.ask("GET /v1/presets")).status, 200);
  } finally {
    alone.close();
  }
});

test("the same person gets the same account, and keeps the name", async () => {
  const token = await it.join("eve");
  const again = await it.signIn("eve at the provider");
  assert.notEqual(again, token);
  assert.equal((await it.ask("GET /v1/me", { token: again })).body.handle, "eve");
  const rename = await it.ask("PUT /v1/me", { token, body: { handle: "eve2" } });
  assert.equal(rename.status, 409);

  const other = await it.signIn("fay");
  for (const [handle, status] of [["eve", 409], ["yap", 422], ["Fay", 422], ["", 422], [7, 422], ["fay", 200]]) {
    assert.equal((await it.ask("PUT /v1/me", { token: other, body: { handle } })).status, status, String(handle));
  }
});

test("a name can only go to one of two who want it at once", async () => {
  const tokens = [await it.signIn("one"), await it.signIn("two")];
  const both = await Promise.all(tokens.map((token) => it.ask("PUT /v1/me", { token, body: { handle: "wanted" } })));
  assert.deepEqual(both.map((answer) => answer.status).sort(), [200, 409]);
});

test("signing out and time end a session, and only that one", async () => {
  const [here, there] = [await it.join("gus"), await it.signIn("gus at the provider")];
  assert.equal((await it.ask("DELETE /v1/session", { token: here })).status, 200);
  assert.equal((await it.ask("GET /v1/me", { token: here })).status, 401);
  assert.equal((await it.ask("GET /v1/me", { token: there })).status, 200);
  it.run("UPDATE sessions SET expires_at = 1 WHERE token_hash = ?", hash(there));
  assert.equal((await it.ask("GET /v1/me", { token: there })).status, 401);
});

test("signing out ends the session at WorkOS too, in the browser", async () => {
  const token = await it.join("ida");
  const { body } = await it.ask("DELETE /v1/session", { token });
  assert.match(body.end, /^session_\w+$/);
  assert.deepEqual((await it.ask("DELETE /v1/session", { token })).body, {});

  const sent = await it.ask(`GET /v1/auth/end?session=${body.end}`);
  assert.equal(sent.status, 302);
  const to = new URL(sent.headers.get("Location"));
  assert.equal(to.origin, it.provider.url);
  assert.equal(to.searchParams.get("return_to"), `${it.url}/v1/auth/ended`);
  const back = await fetch(to);
  assert.equal(it.provider.ended.at(-1), body.end);
  assert.match(await back.text(), /You're signed out/);
  for (const bad of ["", "session_", "x", "session_1234567890&return_to=https://example.com/%0d%0a", "user_1234567890"]) {
    const answer = await it.ask(`GET /v1/auth/end?session=${encodeURIComponent(bad)}`);
    assert.equal(answer.status, 400, bad);
  }
});

test("who is signed out at WorkOS is signed out here", async () => {
  const [here, there] = [await online.join("jan"), await online.signIn("jan at the provider")];
  assert.equal(online.provider.traded.at(-1).client_secret, "sk_test_local");
  const id = online.get("SELECT workos_session AS id FROM sessions WHERE token_hash = ?", hash(here)).id;
  const me = async (token) => (await online.ask("GET /v1/me", { token })).status;

  // Not from WorkOS, from long ago, or changed on the way: nothing happens.
  const [, late] = [0, Date.now() - 6 * 60_000];
  for (const how of [{ secret: "whsec_other" }, { at: late }, { headers: { "WorkOS-Signature": "" } }, { headers: { "WorkOS-Signature": `t=${Date.now()}, v1=${"0".repeat(64)}` } }]) {
    assert.equal((await online.event("session.revoked", { id }, how)).status, 401);
  }
  assert.equal(await me(here), 200);
  // Where no secret is set nobody is listened to.
  assert.equal((await it.event("session.revoked", { id })).status, 404);

  for (let time = 0; time < 2; time++) assert.equal((await online.event("session.revoked", { id })).status, 200);
  assert.deepEqual([await me(here), await me(there)], [401, 200]);
  assert.equal((await online.event("user.updated", { id: userOf("jan at the provider") })).status, 200);
  assert.equal(await me(there), 200);
});

test("who is deleted at WorkOS is gone here, and the other way round", async () => {
  const kim = await online.join("kim");
  await online.share(kim, chain(3));
  assert.equal((await online.event("user.deleted", { id: userOf("kim at the provider") })).status, 200);
  assert.equal((await online.ask("GET /v1/me", { token: kim })).status, 401);
  assert.equal((await online.ask("GET /v1/presets?creator=kim")).body.presets.length, 0);

  const lea = await online.join("lea");
  await online.share(lea, chain(4));
  online.provider.down = true;
  assert.equal((await online.ask("DELETE /v1/me", { token: lea })).status, 503);
  assert.equal((await online.ask("GET /v1/presets?creator=lea")).body.presets.length, 1);
  online.provider.down = false;
  assert.equal((await online.ask("DELETE /v1/me", { token: lea })).status, 200);
  assert.deepEqual(online.provider.deleted, [userOf("lea at the provider")]);
  assert.equal((await online.ask("GET /v1/presets?creator=lea")).body.presets.length, 0);
  // WorkOS says so too, and by then there is nobody.
  assert.equal((await online.event("user.deleted", { id: userOf("lea at the provider") })).status, 200);
});

test("someone who was banned can't come back", async () => {
  const token = await it.join("hal");
  it.run("UPDATE accounts SET banned_at = 1 WHERE handle = 'hal'");
  assert.equal((await it.ask("POST /v1/presets", { token, body: chain(1) })).status, 401);
  const { to } = await it.browse("hal at the provider");
  assert.equal(to.searchParams.get("error"), "banned");
  assert.equal(to.searchParams.get("code"), null);
});

test("a token in the wrong shape is no token", async () => {
  for (const Authorization of ["Bearer", "Bearer x", "Basic YTpi", `Bearer ${hash("made up")}`, `Bearer ' OR 1=1 --`]) {
    assert.equal((await it.ask("GET /v1/me", { headers: { Authorization } })).status, 401, Authorization);
  }
});

test("who never picked a name is forgotten in time, at WorkOS too", async () => {
  await online.signIn("ned at the provider");
  await online.signIn("new at the provider");
  const ned = userOf("ned at the provider");
  online.run("UPDATE accounts SET created_at = 1 WHERE workos_user = ?", ned);
  const there = () => online.all("SELECT workos_user FROM accounts WHERE handle IS NULL").map((row) => row.workos_user);
  const night = async () => assert.equal((await fetch(`${online.url}/cdn-cgi/handler/scheduled`)).status, 200);
  // With WorkOS away nothing is lost track of.
  online.provider.down = true;
  await night();
  assert(there().includes(ned));
  online.provider.down = false;
  await night();
  assert(online.provider.deleted.includes(ned));
  assert(!there().includes(ned));
  assert(there().includes(userOf("new at the provider")));
});
