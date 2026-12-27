import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { chain, stage } from "./stage.mjs";

let it, ann, eve;
const people = [];
before(async () => {
  it = await stage();
  ann = await it.join("ann");
  eve = await it.join("eve");
  it.run("UPDATE accounts SET role = 'moderator' WHERE handle = 'eve'");
  for (let n = 0; n < 6; n++) people.push(await it.join(`person-${n}`));
});
after(() => it?.close());

let gain = 0;
const next = (more) => chain((gain += 0.1), more);
const mine = { mine: true };
const report = (id, token, reason = "spam") => it.ask(`POST /v1/presets/${id}/reports`, { token, body: { reason } });
const decide = (id, body, token = eve) => it.ask(`POST /v1/moderation/${id}`, { token, body });
const look = async (id) => (await it.ask(`GET /v1/moderation/${id}`, { token: eve })).body;
const own = async (id, token = ann) =>
  (await it.ask("GET /v1/me/presets", { token })).body.presets.find((card) => card.id === id);
const strikes = (name) => it.get("SELECT strikes FROM accounts WHERE handle = ?", name).strikes;

test("a moderator sees all of a hidden preset, and nobody else does", async () => {
  const { id } = await it.share(ann, next({ about: "With a keygen" }));
  const { card, package: made, reports, history } = await look(id);
  assert.equal(card.status, "held");
  assert.equal(made.chain.effects.length, 1);
  assert.deepEqual(reports, {});
  assert.deepEqual(history.map((one) => one.action), ["publish"]);
  for (const [token, status] of [[undefined, 401], [ann, 404], [people[0], 404]]) {
    assert.equal((await it.ask(`GET /v1/moderation/${id}`, { token })).status, status);
  }
  assert.equal((await it.ask("GET /v1/moderation/p5", { token: eve })).status, 404);
});

test("who is taken down reads why, and where to write", async () => {
  const { id } = await it.share(ann, next());
  for (const reason of [undefined, "because", "toString"]) {
    assert.equal((await decide(id, { action: "remove", reason })).status, 422, reason);
  }
  assert.equal((await decide(id, { action: "remove", reason: "stolen" })).status, 200);
  const card = await own(id);
  assert.equal(card.status, "removed");
  assert.equal(card.note, "Taken down because it looks like someone else's work. Not right? Write to help@example.com.");
  assert.deepEqual((await look(id)).history[0].detail, "stolen");
});

test("it counts how often someone was taken down, also when they delete it", async () => {
  const token = await it.join("again");
  const first = (await it.share(token, next())).id;
  const second = (await it.share(token, next())).id;
  for (const id of [first, first, second]) await decide(id, { action: "remove", reason: "spam" });
  assert.equal(strikes("again"), 2);
  await it.ask(`DELETE /v1/presets/${first}`, { token });
  assert.equal(strikes("again"), 2);
  // A mistake that is put right doesn't count.
  await decide(second, { action: "restore" });
  assert.equal(strikes("again"), 1);
  assert.equal((await own(second, token)).status, "live");
  await decide(second, { action: "restore" });
  assert.equal(strikes("again"), 1);
});

test("what was found to be fine can't be hidden by the same people again", async () => {
  const { id } = await it.share(ann, next());
  const [a, b, c, d, e, f] = people;
  for (const token of [a, b, c]) await report(id, token);
  assert.equal((await own(id)).status, "held");
  assert.match((await own(id)).note, /^Hidden automatically/);
  await decide(id, { action: "restore" });
  for (const token of [a, b, c, d, e]) assert.equal((await report(id, token)).status, 200);
  assert.equal((await own(id)).status, "live");
  assert.deepEqual((await look(id)).reports, { spam: 2 });
  await report(id, f);
  assert.equal((await own(id)).status, "held");

  // Once it is another preset, they count again.
  await decide(id, { action: "restore" });
  await it.ask(`PUT /v1/presets/${id}`, { token: ann, body: next() });
  for (const token of [a, b, c]) await report(id, token, "loud");
  assert.equal((await own(id)).status, "held");
});

test("a moderator doesn't share what its creator took back", async () => {
  const { id } = await it.share(ann, next());
  await report(id, people[0]);
  await it.ask(`POST /v1/presets/${id}/unpublish`, { token: ann });
  assert.equal((await decide(id, { action: "restore" })).status, 200);
  assert.equal((await own(id)).status, "draft");
  assert.equal((await it.ask(`GET /v1/presets/${id}`)).status, 404);
  const { waiting } = (await it.ask("GET /v1/moderation", { token: eve })).body;
  assert(!waiting.some((one) => one.card.id === id));
});

test("a decision is about what was looked at", async () => {
  const { id } = await it.share(ann, next({ about: "Cracked" }));
  const { revision } = (await look(id)).card;
  await it.ask(`PUT /v1/presets/${id}`, { token: ann, body: next({ about: "Something worse, cracked" }) });
  assert.equal((await decide(id, { action: "restore", revision })).status, 409);
  assert.equal((await own(id)).status, "held");
  assert.equal((await decide(id, { action: "restore", revision: revision + 1 })).status, 200);
});

test("nobody decides about their own, or bans a moderator", async () => {
  const other = await it.join("second-look");
  it.run("UPDATE accounts SET role = 'moderator' WHERE handle = 'second-look'");
  const { id } = await it.share(eve, next({ about: "Cracked" }));
  for (const action of ["restore", "remove", "ban"]) {
    assert.equal((await decide(id, { action, reason: "spam" })).status, 403, action);
  }
  assert.equal((await decide(id, { action: "ban", reason: "spam" }, other)).status, 403);
  assert.equal((await decide(id, { action: "restore" }, other)).status, 200);
});

test("the longest wait comes first", async () => {
  const held = [];
  for (let n = 0; n < 3; n++) held.push((await it.share(people[1], next({ about: "Cracked" }))).id);
  const { waiting } = (await it.ask("GET /v1/moderation", { token: eve })).body;
  const ids = waiting.map((one) => one.card.id).filter((id) => held.includes(id));
  assert.deepEqual(ids, held);
  assert.equal(waiting.find((one) => one.card.id === held[0]).strikes, 0);
});

test("the moderator's tool signs in, decides and signs out", async () => {
  const { id } = await it.share(people[2], next({ title: "For the tool", about: "Cracked" }));
  const file = fileURLToPath(new URL("../dev/moderate.mjs", import.meta.url));
  const tool = spawn(process.execPath, [file, "--at", it.url, "--no-browser"]);
  let said = "";
  tool.stdout.on("data", (part) => (said += part));
  tool.stderr.on("data", (part) => (said += part));
  const until = async (what) => {
    for (const end = Date.now() + 10_000; !what.test(said); ) {
      assert(Date.now() < end && tool.exitCode === null, said);
      await new Promise((done) => setTimeout(done, 20));
    }
    return what.exec(said);
  };
  try {
    const [, address] = await until(/Open: (\S+)/);
    // The user's browser, with its cookie.
    it.provider.next = "eve at the provider";
    const started = await fetch(address, { redirect: "manual" });
    const granted = await fetch(started.headers.get("Location"), { redirect: "manual" });
    const Cookie = started.headers.get("Set-Cookie").split(";")[0];
    const back = await fetch(granted.headers.get("Location"), { redirect: "manual", headers: { Cookie } });
    // Nobody else on this PC can answer for the browser.
    const wrong = new URL(back.headers.get("Location"));
    wrong.searchParams.set("state", "x".repeat(43));
    assert.equal((await fetch(wrong)).status, 404);
    assert.equal((await fetch(back.headers.get("Location"))).status, 200);
    await until(/Signed in as eve/);
    const before = it.get("SELECT count(*) AS n FROM sessions").n;

    tool.stdin.write(`list\nrestore ${id}\n`);
    await until(new RegExp(`${id}  held  “For the tool” by person-2[^]*Look at it first`));
    tool.stdin.write(`show ${id}\nremove ${id}\n`);
    await until(/Text: Cracked[^]*"kind":"gain"[^]*Pick a reason/);
    tool.stdin.write(`remove ${id} other\n`);
    await until(/Done\./);
    assert.equal((await own(id, people[2])).status, "removed");
    tool.stdin.write("quit\n");
    await until(/auth\/end\?session=session_/);
    assert.equal(it.get("SELECT count(*) AS n FROM sessions").n, before - 1);
    // The token is never shown.
    assert(!/Bearer|"token"/.test(said));
  } finally {
    tool.kill();
  }
});
