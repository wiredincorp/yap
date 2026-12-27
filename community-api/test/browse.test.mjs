import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { address, stage } from "./stage.mjs";

const MANY = 6000;
let it;
before(async () => {
  it = await stage();
  // Straight into the database: this is about reading a lot of them.
  it.run("INSERT INTO accounts (id, workos_user, handle, created_at) VALUES (1, 'a', 'ann', 0), (2, 'b', 'bob', 0)");
  const add = it.database.prepare(
    `INSERT INTO presets VALUES (?1, ?2, ?3, ?4, lower(?4), '', 'CC0-1.0', ?5, '["gain"]', '[0]', ?6, ?7, '', 0, ?8, 1, 'print ' || ?1, ?9, ?9)`,
  );
  const tag = it.database.prepare("INSERT INTO preset_tags VALUES (?, ?)");
  const words = it.database.prepare("INSERT INTO preset_search (rowid, title, words) VALUES (?, ?, ?)");
  const plugin = it.database.prepare("INSERT INTO preset_plugins VALUES (?, 0, ?, 'Air', '', '')");
  it.database.exec("BEGIN");
  for (let id = 1; id <= MANY; id++) {
    const tags = [id % 3 ? "warm" : "dark", ...(id === 5900 ? ["robot"] : [])];
    const owner = id % 200 ? 1 : 2;
    add.run(id, owner, owner === 1 ? "ann" : "bob", `Take: ${id % 7}`, JSON.stringify(tags), id % 1000 ? 0 : 1, id % 10 ? "live" : "draft", id % 5, 1_000_000 + (id % 9));
    for (const name of tags) tag.run(name, id);
    if (id % 1000 === 0) plugin.run(id, "0123456789ABCDEF0123456789ABCDEF");
    words.run(id, `take ${id % 7}`, `take ${id % 7} ${id === 77 ? "single" : "many"} ${tags.join(" ")}`);
  }
  it.database.exec("COMMIT");
});
after(() => it?.close());

const page = async (query) => {
  const answer = await it.ask(`GET /v1/presets?${new URLSearchParams(query)}`);
  assert.equal(answer.status, 200, JSON.stringify(answer.body));
  return answer;
};

/** Every page of a list, one after the other. */
async function every(query) {
  const [ids, pages] = [[], []];
  let cursor = "";
  do {
    const { body, read } = await page({ ...query, limit: 60, cursor });
    ids.push(...body.presets.map((card) => Number(card.id.slice(1))));
    pages.push({ ...body, read });
    cursor = body.next;
  } while (cursor);
  assert.equal(new Set(ids).size, ids.length, "each once");
  return { ids, pages };
}

test("each order shows every preset once, in order", async () => {
  const keys = { popular: (id) => [-(id % 5), -id], new: (id) => [-(id % 9), -id], name: (id) => [id % 7, id] };
  await Promise.all(
    Object.entries(keys).map(async ([sort, key]) => {
      const { ids } = await every({ sort });
      const right = Array.from({ length: MANY }, (_, index) => index + 1)
        .filter((id) => id % 10)
        .sort((a, b) => key(a)[0] - key(b)[0] || key(a)[1] - key(b)[1]);
      assert.deepEqual(ids, right, sort);
    }),
  );
});

test("a filter few pass finds them all, a bit at a time", async () => {
  // Looking further than one page may, so some pages are short and go on.
  const tags = it.all("SELECT preset_id AS id FROM preset_tags WHERE tag = 'dark' AND preset_id % 10 <> 0");
  const dark = await every({ tag: "dark" });
  assert.deepEqual(dark.ids.toSorted((a, b) => a - b), tags.map((row) => row.id));
  const none = await every({ plugins: "some", tag: "dark" });
  assert.deepEqual(none.ids, []);
  assert(none.pages.length > 5);
  for (const { read } of [...dark.pages, ...none.pages]) assert(read < 6000, `${read} rows`);
});

test("what one page reads doesn't grow with the list", async () => {
  for (const [query, most] of [
    [{}, 500],
    [{ sort: "new" }, 500],
    [{ sort: "name", limit: 60 }, 600],
    [{ tag: "warm" }, 1500],
    [{ plugins: "some" }, 3000],
    [{ q: "take" }, 2500],
    [{ q: "single" }, 20],
    [{ creator: "bob" }, 200],
  ]) {
    const { read, body } = await page(query);
    assert(read <= most, `${JSON.stringify(query)}: ${read} rows`);
    if (body.next && !query.q && !query.creator) {
      const after = await page({ ...query, cursor: body.next });
      assert(after.read <= 2600, `${JSON.stringify(query)}, next: ${after.read} rows`);
    }
  }
});

test("the count is right as far as it goes", async () => {
  const count = async (query) => {
    const { body } = await page(query);
    return [body.total, body.more];
  };
  assert.deepEqual(await count({}), [300, true]);
  assert.deepEqual(await count({ q: "single" }), [1, false]);
  assert.deepEqual(await count({ tag: "robot" }), [0, false]);
  const first = await page({ sort: "name" });
  const next = await page({ sort: "name", cursor: first.body.next });
  assert.deepEqual([next.body.total, next.body.more], [0, false]);
});

test("words, tags, people and plugins narrow the list together", async () => {
  const { ids } = await every({ q: "TAKE sing", creator: "ann", tag: "warm", plugins: "none" });
  assert.deepEqual(ids, [77]);
  assert.deepEqual((await every({ q: "single", creator: "bob" })).ids, []);
  assert.deepEqual((await every({ q: "ingle" })).ids, []);
});

test("nonsense is told apart from nothing", async () => {
  const first = (await page({})).body.next;
  for (const query of [
    "sort=random",
    "sort=toString",
    "tag=nope",
    "plugins=maybe",
    "limit=x",
    "limit=-1",
    `q=${"x".repeat(201)}`,
    "cursor=%00",
    `sort=name&cursor=${first}`,
    `cursor=${btoa('["popular","1",1]')}`,
    `cursor=${btoa('["popular",1e999,1]')}`,
  ]) {
    const answer = await it.ask(`GET /v1/presets?${query}`);
    assert.equal(answer.status, 400, query);
  }
  assert.equal((await page({ limit: 999 })).body.presets.length, 60);
  assert.equal((await page({ q: "nothinglikethis" })).body.presets.length, 0);
  for (const what of ["GET /", "GET /v2/presets", "PATCH /v1/presets/p1", "POST /v1/me", "GET /v1/presets/p1/x"]) {
    const { status } = await it.ask(what);
    assert([401, 404].includes(status), `${what}: ${status}`);
  }
});

test("one address can't ask without end", async () => {
  const headers = { "CF-Connecting-IP": address() };
  const seen = new Set();
  for (let round = 0; round < 7; round++) {
    const some = await Promise.all(Array.from({ length: 20 }, () => it.ask("GET /v1/presets?limit=1", { headers })));
    for (const answer of some) seen.add(answer.status);
  }
  assert.deepEqual([...seen], [200, 429]);
  assert.equal((await page({})).status, 200);
});
