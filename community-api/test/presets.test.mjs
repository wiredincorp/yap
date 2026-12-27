import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { chain, hash, stage } from "./stage.mjs";

let it, ann, bob;
let gain = 0;
/** Another chain each time: the same one is not shared twice. */
const next = (more) => chain((gain += 0.01), more);
before(async () => {
  it = await stage();
  [ann, bob] = [await it.join("ann"), await it.join("bob")];
});
after(() => it?.close());

const mine = { mine: true };
const listed = async (query = "") => (await it.ask(`GET /v1/presets?limit=60${query}`)).body.presets.map((card) => card.id);

test("a draft is its creator's until it is shared", async () => {
  const made = await it.ask("POST /v1/presets", { token: ann, body: next() });
  assert.equal(made.status, 200);
  assert.equal(made.body.status, "draft");
  const path = `/v1/presets/${made.body.id}`;
  const see = async (token) => (await it.ask(`GET ${path}`, { token })).status;
  assert.deepEqual([await see(), await see(bob), await see(ann)], [404, 404, 200]);
  assert(!(await listed()).includes(made.body.id));
  assert.equal((await it.ask(`POST ${path}/publish`, { token: ann, body: {} })).status, 422);
  assert.equal((await it.ask(`POST ${path}/publish`, { token: ann, body: mine })).body.status, "live");
  const opened = await it.ask(`GET ${path}`);
  // Who made it is what the service knows, not what the file says.
  assert.equal(opened.body.package.creator, "ann");
  assert.equal(opened.body.card.creator, "ann");
  assert((await listed()).includes(made.body.id));
});

test("nobody touches what isn't theirs", async () => {
  const live = (await it.share(ann, next())).id;
  const draft = (await it.ask("POST /v1/presets", { token: ann, body: next() })).body.id;
  const nameless = await it.signIn("nameless");
  const before = it.all("SELECT * FROM presets ORDER BY id");
  for (const [method, end, body] of [
    ["PUT", "", next()],
    ["DELETE", ""],
    ["POST", "/publish", mine],
    ["POST", "/unpublish"],
  ]) {
    for (const [token, id, status] of [
      [undefined, live, 401],
      [hash("made up"), live, 401],
      [nameless, live, 403],
      [bob, live, 403],
      // Not even that it is there.
      [bob, draft, 404],
    ]) {
      const answer = await it.ask(`${method} /v1/presets/${id}${end}`, { token, body });
      assert.equal(answer.status, status, `${method} ${end} ${status}`);
    }
  }
  for (const [what, token, status] of [
    ["GET /v1/moderation", undefined, 401],
    ["GET /v1/moderation", bob, 404],
    [`POST /v1/moderation/${live}`, bob, 404],
    [`POST /v1/presets/${live}/reports`, undefined, 401],
    ["GET /v1/me/presets", undefined, 401],
    ["DELETE /v1/me", undefined, 401],
    ["POST /v1/presets", undefined, 401],
    ["POST /v1/presets", nameless, 403],
  ]) {
    const body = what.startsWith("GET") ? undefined : { action: "remove", reason: "spam" };
    assert.equal((await it.ask(what, { token, body })).status, status, what);
  }
  assert.deepEqual(it.all("SELECT * FROM presets ORDER BY id"), before);
});

test("only a preset on the list of what is allowed gets in", async () => {
  const count = () => it.get("SELECT count(*) AS n FROM presets").n;
  const before = count();
  const plugin = { classId: "0123456789ABCDEF0123456789ABCDEF", name: "Air" };
  const effects = (...effects) => next({ chain: { effects } });
  for (const [what, body, status] of [
    ["not JSON", "{", 422],
    ["nothing", undefined, 422],
    ["a list", "[]", 422],
    ["another format", next({ format: "yap.preset" }), 422],
    ["a later version", next({ version: 2 }), 422],
    ["another field", next({ url: "https://example.com" }), 422],
    ["an effect yap lacks", effects({ kind: "convolver" }), 422],
    ["out of range", effects({ kind: "gain", gainDb: 99 }), 422],
    ["not a number", effects({ kind: "gain", gainDb: "1" }), 422],
    ["a command", effects({ kind: "gain", command: "calc.exe" }), 422],
    ["a path", effects({ kind: "plugin", plugin: { ...plugin, path: "C:\\x.vst3" } }), 422],
    ["a plugin's state", effects({ kind: "plugin", plugin: { ...plugin, state: "AB+/" } }), 422],
    ["a link", effects({ kind: "plugin", plugin: { ...plugin, name: "https://example.com" } }), 422],
    ["a tag of its own", next({ tags: ["buy now"] }), 422],
    ["another license", next({ license: "All rights reserved" }), 422],
    ["text that turns around", next({ title: "a\u202Eb" }), 422],
    ["too many effects", effects(...Array(17).fill({ kind: "gain", gainDb: 0 })), 422],
    ["too large", " ".repeat(70_000), 413],
  ]) {
    const answer = await it.ask("POST /v1/presets", { token: await it.join(`try-${gain * 100 | 0}-${what.length}${status}`), body });
    assert.equal(answer.status, status, what);
    assert(answer.body.error, what);
    gain += 0.01;
  }
  assert.equal(count(), before);
});

test("text from people is only ever text", async () => {
  const title = `Robert'); DROP TABLE presets;--`;
  const { id } = await it.share(ann, next({ title }));
  assert.equal((await it.ask(`GET /v1/presets/${id}`)).body.card.title, title);
  for (const q of [`"`, `' OR 1=1`, `NEAR(a b)`, `words:x`, `* - ^ ( )`, "NOT", "\u0000"]) {
    assert.equal((await it.ask(`GET /v1/presets?q=${encodeURIComponent(q)}`)).status, 200, q);
  }
  for (const id of ["p0", "p-1", "1", "p1;", "p1%20OR%201", "p99999999999999999999", "..%2Fme"]) {
    assert.equal((await it.ask(`GET /v1/presets/${id}`)).status, 404, id);
  }
});

test("a change replaces everything about it", async () => {
  const known = { classId: "F2A24CCD9800AC4900439BB9001CB96A", name: "yap official", vendor: "yap", version: "1.0" };
  const with_ = next({ title: "Zebra", chain: { effects: [{ kind: "plugin", plugin: known }] } });
  const { id } = await it.share(ann, with_);
  const card = async () => (await it.ask(`GET /v1/presets/${id}`)).body.card;
  // The service's own name for a plugin wins over the creator's.
  assert.deepEqual((await card()).needs, [
    { classId: known.classId, name: "Fresh Air", vendor: "Slate Digital", version: "1.0", verified: true },
  ]);
  assert.deepEqual(await listed("&q=zebra+slate"), [id]);
  const changed = await it.ask(`PUT /v1/presets/${id}`, { token: ann, body: next({ title: "Okapi", tags: ["dark"] }) });
  assert.equal(changed.body.revision, 2);
  assert.deepEqual((await card()).needs, []);
  assert.deepEqual(await listed("&q=zebra"), []);
  assert.deepEqual(await listed("&q=OKA"), [id]);
  assert.deepEqual(await listed("&tag=dark"), [id]);
  assert.equal(it.get("SELECT count(*) AS n FROM preset_tags WHERE preset_id = ?", Number(id.slice(1))).n, 1);
});

test("the same chain is in the list once, also when two are quick", async () => {
  const body = next({ title: "First" });
  const { id } = await it.share(ann, body);
  const copy = await it.share(bob, { ...body, title: "All mine" });
  assert.equal(copy.status, 409);
  assert.match(copy.body.error, /“First” by ann/);
  const other = await it.share(bob, next());
  assert.equal((await it.ask(`PUT /v1/presets/${other.id}`, { token: bob, body })).status, 409);
  // Nothing of the refused change stuck.
  assert.equal((await it.ask(`GET /v1/presets/${other.id}`)).body.card.revision, 1);
  assert.equal((await it.ask(`PUT /v1/presets/${id}`, { token: ann, body: { ...body, title: "Renamed" } })).status, 200);

  const same = next();
  const drafts = await Promise.all([ann, bob].map((token) => it.ask("POST /v1/presets", { token, body: same })));
  const shared = await Promise.all(
    [ann, bob].map((token, index) => it.ask(`POST /v1/presets/${drafts[index].body.id}/publish`, { token, body: mine })),
  );
  assert.deepEqual(shared.map((answer) => answer.status).sort(), [200, 409]);
});

test("trying again makes no second preset", async () => {
  const body = next();
  const headers = { "Idempotency-Key": "abc-123" };
  const tries = await Promise.all([1, 2, 3].map(() => it.ask("POST /v1/presets", { token: ann, body, headers })));
  assert.deepEqual(tries.map((answer) => answer.status), [200, 200, 200]);
  assert.equal(new Set(tries.map((answer) => answer.body.id)).size, 1);
  assert.equal((await it.ask("POST /v1/presets", { token: ann, body: next(), headers })).status, 409);
  // Someone else's key is another key.
  assert.equal((await it.ask("POST /v1/presets", { token: bob, body, headers })).status, 200);
  const bad = { "Idempotency-Key": "a b" };
  assert.equal((await it.ask("POST /v1/presets", { token: ann, body, headers: bad })).status, 400);
  // Once it is deleted, its key makes a new one.
  await it.ask(`DELETE /v1/presets/${tries[0].body.id}`, { token: ann });
  assert.equal((await it.ask("POST /v1/presets", { token: ann, body, headers })).status, 200);
});

test("a person counts once, a guest and the creator never", async () => {
  const { id } = await it.share(ann, next());
  const add = async (token) => (await it.ask(`POST /v1/presets/${id}/adds`, { token })).body.adds;
  assert.deepEqual([await add(), await add(ann), await add(bob), await add(bob)], [0, 0, 1, 1]);
});

test("reports hide a preset until a moderator looks", async () => {
  const { id } = await it.share(ann, next());
  const report = (token, reason) => it.ask(`POST /v1/presets/${id}/reports`, { token, body: { reason } });
  assert.equal((await report(ann, "spam")).status, 409);
  assert.equal((await report(bob, "because")).status, 422);
  for (let times = 0; times < 4; times++) assert.equal((await report(bob, "spam")).status, 200);
  assert((await listed()).includes(id));
  await report(await it.join("cat"), "stolen");
  await report(await it.join("dan"), "stolen");
  assert(!(await listed()).includes(id));
  // Its creator can't bring it back alone.
  await it.ask(`POST /v1/presets/${id}/unpublish`, { token: ann });
  assert.equal((await it.ask(`POST /v1/presets/${id}/publish`, { token: ann, body: mine })).status, 409);
  const own = await it.ask("GET /v1/me/presets", { token: ann });
  assert.match(own.body.presets.find((card) => card.id === id).note, /reported/);

  const eve = await it.join("eve");
  it.run("UPDATE accounts SET role = 'moderator' WHERE handle = 'eve'");
  const queue = (await it.ask("GET /v1/moderation", { token: eve })).body.waiting;
  assert.deepEqual(queue.find((one) => one.card.id === id).reports, { spam: 1, stolen: 2 });
  const decide = (action, which = id) => it.ask(`POST /v1/moderation/${which}`, { token: eve, body: { action, reason: "other" } });
  assert.equal((await decide("nothing")).status, 422);
  assert.equal((await decide("restore")).status, 200);
  assert((await listed()).includes(id));
  assert.equal((await decide("remove")).status, 200);
  assert(!(await listed()).includes(id));
  assert.equal((await it.ask(`POST /v1/presets/${id}/publish`, { token: ann, body: mine })).status, 409);

  const zed = await it.join("zed");
  const theirs = await it.share(zed, next());
  assert.equal((await decide("ban", theirs.id)).status, 200);
  assert.equal((await it.ask("GET /v1/me", { token: zed })).status, 401);
  assert.equal((await it.ask(`GET /v1/presets/${theirs.id}`)).status, 404);
  const actions = it.all("SELECT action FROM audit WHERE actor_id = (SELECT id FROM accounts WHERE handle = 'eve') AND action <> 'sign in' AND action <> 'name'");
  assert.deepEqual(actions.map((row) => row.action), ["restore", "remove", "ban"]);
});

test("odd words wait for a person, also when they come later", async () => {
  const odd = await it.share(bob, next({ about: "With a keygen for the plugin" }));
  assert.equal(odd.body.status, "held");
  const { id } = await it.share(bob, next());
  const changed = await it.ask(`PUT /v1/presets/${id}`, { token: bob, body: next({ title: "Cracked" }) });
  assert.equal(changed.body.status, "held");
  assert(changed.body.note);
});

test("who leaves takes everything along, and nobody becomes them", async () => {
  const token = await it.join("gone");
  const { id } = await it.share(token, next({ title: "Farewell" }));
  const other = (await it.share(ann, next())).id;
  await it.ask(`POST /v1/presets/${other}/adds`, { token });
  await it.ask(`POST /v1/presets/${other}/reports`, { token, body: { reason: "loud" } });
  const account = it.get("SELECT id FROM accounts WHERE handle = 'gone'").id;
  assert.equal((await it.ask("DELETE /v1/me", { token })).status, 200);

  assert.equal((await it.ask("GET /v1/me", { token })).status, 401);
  assert.equal((await it.ask(`GET /v1/presets/${id}`)).status, 404);
  assert.deepEqual(await listed("&q=farewell"), []);
  const number = Number(id.slice(1));
  for (const [table, column, value] of [
    ["accounts", "id", account],
    ["sessions", "account_id", account],
    ["presets", "owner_id", account],
    ["reports", "account_id", account],
    ["adds", "account_id", account],
    ["usage", "account_id", account],
    ["packages", "preset_id", number],
    ["preset_tags", "preset_id", number],
    ["preset_search", "rowid", number],
  ]) {
    assert.equal(it.get(`SELECT count(*) AS n FROM ${table} WHERE ${column} = ?`, value).n, 0, table);
  }
  const again = await it.signIn("someone else");
  assert.equal((await it.ask("PUT /v1/me", { token: again, body: { handle: "gone" } })).status, 409);
  // And who never picked a name can leave too.
  assert.equal((await it.ask("DELETE /v1/me", { token: again })).status, 200);
});

test("too much at once is refused for a while", async () => {
  const token = await it.join("busy");
  for (let index = 0; index < 10; index++) assert.equal((await it.share(token, next())).status, 200);
  const last = await it.share(token, next());
  assert.equal(last.status, 429);
  assert(last.headers.get("Retry-After"));
  it.run("UPDATE usage SET since = since - 86400000 WHERE what = 'publish'");
  assert.equal((await it.ask(`POST /v1/presets/${last.id}/publish`, { token, body: mine })).status, 200);
});

test("a person can have so many presets", async () => {
  const token = await it.join("hoarder");
  const tries = [];
  for (let index = 0; index < 52; index++) tries.push((await it.ask("POST /v1/presets", { token, body: next() })).status);
  assert.deepEqual([tries.filter((status) => status === 200).length, tries.at(-1)], [50, 409]);
  assert.equal(it.get("SELECT count(*) AS n FROM presets WHERE owner_id = (SELECT id FROM accounts WHERE handle = 'hoarder')").n, 50);
  // What was refused left nothing behind.
  assert.equal(it.get("SELECT count(*) AS n FROM packages").n, it.get("SELECT count(*) AS n FROM presets").n);
});
