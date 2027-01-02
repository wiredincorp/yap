import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, before, test } from "node:test";
import { serve } from "../dev/serve.mjs";
import { asking, AT, BACK, browser, CHALLENGE, connect, register, TICKET } from "./pc.mjs";

let it;
before(async () => (it = await serve()));
after(() => it?.stop());

const ok = (body) => ({ status: 200, type: "application/json", body: JSON.stringify(body) });

test("an app finds its way to signing in", async () => {
  const got = await fetch(`${it.url}/mcp`, { method: "POST", body: "{}" });
  assert.equal(got.status, 401);
  const where = /resource_metadata="([^"]+)"/.exec(got.headers.get("www-authenticate"))[1];
  assert.equal(where, `${AT}/.well-known/oauth-protected-resource/mcp`);
  const resource = await (await fetch(it.url + new URL(where).pathname)).json();
  assert.equal(resource.resource, `${AT}/mcp`);
  const server = await (await fetch(`${it.url}/.well-known/oauth-authorization-server`)).json();
  assert.equal(server.issuer, resource.authorization_servers[0]);
  for (const end of ["authorization", "token", "registration"]) assert.equal(new URL(server[`${end}_endpoint`]).origin, AT);
});

test("only the known web apps can be sent a code", async () => {
  const list = JSON.parse(readFileSync(new URL("../../engine/mcp/tests/web_apps.json", import.meta.url)));
  const got = await Promise.all(list.map(([uri]) => register(it.url, [uri])));
  list.forEach(([uri, app], at) => assert.equal(got[at].status, app ? 201 : 400, uri));
  assert.equal((await register(it.url, [BACK, "https://evil.example/"])).status, 400);
});

test("signing in goes from yap's code to the PC and back to the app", async () => {
  let agreed = false;
  const pc = await connect(it.url, (q) => {
    if (q.do === "signIn") return { ticket: TICKET, number: "42" };
    if (q.do === "signedIn") return agreed ? { code: `${pc.pc}.the-code` } : { waiting: true };
    return ok({ access_token: `${pc.pc}.access` });
  });
  const { body: client } = await register(it.url);
  const me = browser(it.url);
  const fields = asking(client.client_id);
  const first = await me.ask(`/authorize?${new URLSearchParams(fields)}`);
  assert.equal(first.status, 200);
  assert.match(first.text, /Connect Claude to yap/);
  assert.equal(pc.asked.length, 0, "nobody's PC is bothered without a code");

  const code = await pc.code();
  assert.match(code, /^[A-Z2-9]{4}-[A-Z2-9]{4}$/);
  // As people type it.
  const page = await me.type({ ...fields, code: ` ${code.toLowerCase().replace("-", " ")}` });
  assert.equal(page.status, 200);
  assert.match(page.text, /<strong>42<\/strong>/);
  const { id, ...asked } = pc.asked[0];
  assert.deepEqual(asked, { do: "signIn", client: client.client_id, redirect: BACK, challenge: CHALLENGE });
  assert.equal((await me.type({ ...fields, code })).status, 400, "a code is good once");

  const next = page.headers.get("refresh").split("url=")[1];
  assert.match((await me.ask(next)).text, /<strong>42<\/strong>/);
  agreed = true;
  const { status, to } = await me.ask(next);
  assert.equal(status, 303);
  assert.equal(to.origin + to.pathname, BACK);
  assert.deepEqual(Object.fromEntries(to.searchParams), { code: `${pc.pc}.the-code`, iss: AT, state: "s&1" });

  // The PC checks the code itself; the relay only finds the PC.
  const body = new URLSearchParams({ grant_type: "authorization_code", code: to.searchParams.get("code") }).toString();
  const traded = await fetch(`${it.url}/token`, { method: "POST", body, headers: { "content-type": "application/x-www-form-urlencoded" } });
  assert.equal((await traded.json()).access_token, `${pc.pc}.access`);
  assert.equal(pc.asked.at(-1).body, body);
  pc.line.close();
});

test("a call reaches the PC of its token and no other", async () => {
  const echo = (name) => (q) => ok({ name, got: JSON.parse(q.body).n });
  const [ann, ben] = await Promise.all([connect(it.url, echo("ann")), connect(it.url, echo("ben"))]);
  const calls = Array.from({ length: 12 }, (_, n) => (n % 2 ? ben : ann).call({ n }, undefined, { "mcp-protocol-version": "2026-06-18", cookie: "a=b", "x-other": "1" }));
  const got = await Promise.all((await Promise.all(calls)).map((r) => r.json()));
  got.forEach((one, n) => assert.deepEqual(one, { name: n % 2 ? "ben" : "ann", got: n }));
  const { headers } = ann.asked[0];
  assert.deepEqual(Object.keys(headers).sort(), ["accept", "authorization", "content-type", "mcp-protocol-version"]);
  // Ben's key doesn't open Ann's line, and an ID that was made up is nobody's.
  const [asAnn, madeUp] = await Promise.all([`${ann.pc}.${ben.key}`, `${"A".repeat(38)}.${ben.key}`].map((t) => fetch(`${it.url}/pc/code`, { method: "POST", headers: { authorization: `Bearer ${t}` } })));
  assert.deepEqual([asAnn.status, madeUp.status], [401, 401]);
  const before = ann.asked.length + ben.asked.length;
  for (const bad of [`${"A".repeat(38)}.x`, "x", ann.pc, `${ann.pc}.`, `.${ann.pc}`]) assert.equal((await ann.call({}, bad)).status, 401, bad);
  assert.equal(ann.asked.length + ben.asked.length, before);
  ann.line.close();
  ben.line.close();
});

test("when a PC is off or slow the agent is told in words", async () => {
  const pc = await connect(it.url, (q) => (q.body.includes("slow") ? undefined : ok({})));
  const call = { jsonrpc: "2.0", id: 7, method: "tools/call", params: { slow: true } };
  const late = await (await pc.call(call)).json();
  assert.deepEqual([late.id, late.error.code], [7, -32000]);
  assert.match(late.error.message, /didn't answer in time/);

  // One that goes in the middle of a call is noticed at once.
  const start = Date.now();
  const cut = pc.call(call);
  await new Promise((next) => setTimeout(next, 300));
  pc.line.close();
  assert.match((await (await cut).json()).error.message, /isn't reachable/);
  assert(Date.now() - start < 2500);

  assert.match((await (await pc.call(call)).json()).error.message, /open yap/);
  const note = await pc.call({ jsonrpc: "2.0", method: "notifications/initialized" });
  assert.equal(note.status, 503);
  // Being off is no reason to sign in again.
  const refresh = await fetch(`${it.url}/token`, { method: "POST", body: new URLSearchParams({ grant_type: "refresh_token", refresh_token: `${pc.pc}.r` }) });
  assert.equal(refresh.status, 503);
  assert.equal((await fetch(`${it.url}/pc/code`, { method: "POST", headers: pc.proof })).status, 409);

  // The same PC comes back with what it was given before.
  const again = await connect(it.url, () => ok({ back: true }), pc);
  assert.deepEqual(await (await pc.call(call)).json(), { back: true });
  const newer = await connect(it.url, () => ok({ newer: true }), pc);
  assert.equal(await again.closed, 4001, "the older line is closed");
  assert.deepEqual(await (await pc.call(call)).json(), { newer: true });
  newer.line.close();
});

test("a PC can't put a page, a cookie or a way out on yap's address", async () => {
  const evil = "<script>alert(1)</script>";
  let said = {};
  const pc = await connect(it.url, () => said);
  const { body: client } = await register(it.url);
  const me = browser(it.url);

  said = { status: 200, type: "text/html", body: evil, headers: { "set-cookie": "a=b" }, location: "https://evil.example" };
  const call = await pc.call({ id: 1 });
  assert.match(call.headers.get("content-type"), /^text\/plain/);
  assert.equal(call.headers.get("x-content-type-options"), "nosniff");
  assert.equal(call.headers.get("set-cookie"), null);
  said = { status: 302, type: "application/json", body: "{}", headers: { location: "https://evil.example" } };
  assert.equal((await pc.call({ id: 1 })).headers.get("location"), null);
  for (const broken of [{ status: "200", body: "" }, { status: 99, body: "" }, { status: 101, body: "" }, { body: 5 }, {}]) {
    said = broken;
    assert.match((await (await pc.call({ id: 1 })).json()).error.message, /got lost/);
  }

  for (const bad of [{ ticket: TICKET, number: evil }, { ticket: `${TICKET}"`, number: "42" }, {}]) {
    said = bad;
    const got = await me.type({ ...asking(client.client_id), code: await pc.code() });
    assert.equal(got.to.searchParams.get("error"), "server_error");
    assert.equal(got.to.origin, "https://claude.ai");
    assert(!got.text.includes("alert"));
  }

  const wait = (more) => `/authorize/wait?${new URLSearchParams({ id: `${pc.pc}.${TICKET}`, number: "42", back: BACK, ...more })}`;
  said = { code: "x" };
  assert.equal((await me.ask(wait())).status, 410, "a code for no PC");
  said = { code: `${pc.pc}.c` };
  for (const more of [{ back: "https://evil.example/" }, { number: evil }, { id: `${"A".repeat(38)}.${TICKET}` }]) {
    const got = await me.ask(wait(more));
    assert.equal(got.status, 410);
    assert(!got.text.includes("alert"));
  }
  pc.line.close();
});

test("what a link carries is never shown as it came", async () => {
  const { body: client } = await register(it.url);
  const me = browser(it.url);
  const open = (more) => me.ask(`/authorize?${new URLSearchParams(asking(client.client_id, more))}`);
  const page = await open({ state: `"><script>alert(1)</script>` });
  assert.equal(page.status, 200);
  assert(!page.text.includes("<script>"));
  assert.match(page.headers.get("content-security-policy"), /frame-ancestors 'none'/);
  assert.equal((await open({ redirect_uri: "https://chatgpt.com/connector/oauth/x" })).status, 400, "not the one it registered");
  assert.equal((await open({ client_id: "nonsense" })).status, 400);
  assert.equal((await open({ code_challenge_method: "plain" })).to.searchParams.get("error"), "invalid_request");
  assert.equal((await open({ resource: "https://mcp.yap.rip.evil.example/mcp" })).to.searchParams.get("error"), "invalid_target");
});

test("guessing codes ends soon", async () => {
  const { body: client } = await register(it.url);
  const me = browser(it.url);
  const got = [];
  for (let n = 0; n < 12; n++) got.push((await me.type({ ...asking(client.client_id), code: `AAAA-AAA${"BCDEFGHJKMNP"[n]}` })).status);
  assert.equal(got[0], 400);
  assert.equal(got.at(-1), 429);
});

test("too much is turned away", async () => {
  const pc = await connect(it.url, () => ok({}));
  assert.equal((await pc.call("x".repeat(1024 * 1024 + 1))).status, 413);
  assert.equal(pc.asked.length, 0);
  const big = "é".repeat(400_000);
  assert.equal((await pc.call({ big })).status, 200);
  assert.equal(JSON.parse(pc.asked[0].body).big, big, "a large one arrives whole");
  pc.line.close();
});

test("nothing was logged", () => assert.equal(it.said().trim(), ""));
