import assert from "node:assert/strict";
import { test } from "node:test";
import { stagingFetch } from "../dev/staging-worker.mjs";

const client = "client_example12345";
const api = "https://api.workos.com";
const discovery = `${api}/user_management/${client}/.well-known/openid-configuration`;
const keys = `${api}/sso/jwks/${client}`;
const token = `${api}/user_management/authenticate`;

test("staging sends only WorkOS discovery, public keys and the code exchange via Node", async () => {
  const send = stagingFetch(client, async (url, init) => {
    assert.equal(init.redirect, "manual");
    assert.ok(init.signal instanceof AbortSignal);
    const headers = new Headers(init.headers);
    assert.equal(headers.has("cookie"), false);
    assert.equal(headers.has("authorization"), false);
    if (url === token) {
      assert.equal(init.method, "POST");
      assert.equal(init.body, '{"code":"example"}');
      assert.equal(headers.get("content-type"), "application/json");
    } else {
      assert.equal(init.method, "GET");
      assert.equal(init.body, undefined);
    }
    return new Response(null, { status: 302 });
  });
  for (const url of [discovery, keys, token]) {
    const headers = { cookie: "example", authorization: "example" };
    const init = url === token ? { method: "POST", body: '{"code":"example"}' } : {};
    assert.equal((await send(new Request(url, { ...init, headers }))).status, 302);
  }
});

test("staging rejects other destinations, clients and methods before sending anything", async () => {
  assert.throws(() => stagingFetch("../other"), /Invalid staging client/);
  const send = stagingFetch(client, () => assert.fail("unexpected network call"));
  for (const url of [
    token, keys + "?extra", discovery.replace("https:", "http:"),
    discovery.replace(client, "client_someoneelse"), keys.replace("workos.com", "workos.com.example.org"),
  ]) {
    await assert.rejects(send(new Request(url)), /Unexpected staging request/);
  }
  await assert.rejects(send(new Request(keys, { method: "POST" })), /Unexpected staging request/);
});
