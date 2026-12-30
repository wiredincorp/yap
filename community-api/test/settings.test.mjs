import assert from "node:assert/strict";
import { request } from "node:http";
import { after, before, test } from "node:test";
import { readFileSync } from "node:fs";
import { chain, stage } from "./stage.mjs";

let it, paused;
before(async () => {
  it = await stage({ vars: { CACHE_SECONDS: "60" } });
  paused = await stage({ vars: { READ_ONLY: "yes", WORKOS_CLIENT_ID: "" } });
});
after(() => {
  it?.close();
  paused?.close();
});

test("only what anyone may see is kept by a cache", async () => {
  const token = await it.join("ann");
  const { id } = await it.share(token, chain(1));
  const cache = async (what, how) => (await it.ask(what, how)).headers.get("Cache-Control");
  const list = await it.ask("GET /v1/presets");
  assert.equal(list.headers.get("Cache-Control"), "public, max-age=60, stale-if-error=86400");
  assert.equal(list.headers.get("Cache-Tag"), id);
  assert.equal(await cache(`GET /v1/presets/${id}`), "public, max-age=60, stale-if-error=86400");
  assert.equal(await cache(`GET /v1/presets/${id}`, { token }), "no-store");
  assert.equal(await cache("GET /v1/me/presets", { token }), "no-store");
  assert.equal(await cache("GET /v1/presets/p5"), "no-store");
  assert.equal(await cache("GET /v1/presets?tag=x"), "no-store");
  // The same list whoever asks, so nobody's own things can end up in it.
  assert.deepEqual((await it.ask("GET /v1/presets", { token })).body, list.body);
  const draft = (await it.ask("POST /v1/presets", { token, body: chain(2) })).body.id;
  assert.equal(await cache(`GET /v1/presets/${draft}`, { token }), "no-store");
});

test("answers say nothing to a browser's page", async () => {
  const { headers } = await it.ask("GET /v1/presets", { headers: { Origin: "https://example.com" } });
  assert.equal(headers.get("Access-Control-Allow-Origin"), null);
  assert.equal(headers.get("X-Content-Type-Options"), "nosniff");
  assert.equal(headers.get("Referrer-Policy"), "no-referrer");
});

test("paused, it can still be read", async () => {
  assert.equal((await paused.ask("GET /v1/presets")).status, 200);
  assert.deepEqual((await paused.ask("GET /v1/health")).body, { ok: true, signIn: false, readOnly: true });
  for (const what of ["POST /v1/presets", "POST /v1/session", "GET /v1/auth/start", "DELETE /v1/me", "PUT /v1/me"]) {
    assert.equal((await paused.ask(what)).status, 503, what);
  }
});

test("with the test sign-in it answers only this PC", async () => {
  const { port } = new URL(it.url);
  const status = await new Promise((done, failed) => {
    const headers = { Host: "presets.example.com" };
    request({ host: "127.0.0.1", port, path: "/v1/health", headers }, (response) => done(response.statusCode))
      .on("error", failed)
      .end();
  });
  assert.equal(status, 421);
});

test("as it is in the repository it can't be published or signed in to", () => {
  const text = readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8").replace(/^\s*\/\/.*$/gm, "");
  const config = JSON.parse(text);
  assert.equal(config.d1_databases[0].database_id, "");
  assert.equal(config.vars.WORKOS_CLIENT_ID, "");
  assert.equal(config.vars.CONTACT, "");
  assert.equal(config.vars.PLACE, "production");
  assert.equal(config.workers_dev, false);
  assert(!/sk_(test|live)_|WORKOS_(API_KEY|WEBHOOK_SECRET)"/.test(text));
});

test("online nobody signs in until everything is set up", async () => {
  const all = { PLACE: "production", WORKOS_CLIENT_ID: "client_x", WORKOS_API_KEY: "key", WORKOS_WEBHOOK_SECRET: "secret", CONTACT: "help@example.com" };
  const signIn = async (vars) => {
    const online = await stage({ vars });
    try {
      return (await online.ask("GET /v1/health")).body.signIn;
    } finally {
      online.close();
    }
  };
  const without = (name) => signIn({ ...all, [name]: "" });
  assert.equal(await signIn(all), true);
  for (const name of ["CONTACT", "WORKOS_API_KEY", "WORKOS_WEBHOOK_SECRET"]) assert.equal(await without(name), false, name);
});
