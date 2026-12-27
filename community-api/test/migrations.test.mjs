import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { after, before, test } from "node:test";
import { stage } from "./stage.mjs";

const folder = new URL("../migrations/", import.meta.url);
let it;
before(async () => (it = await stage()));
after(() => it?.close());

const DAY = 86_400_000;
const preset = (id, more = {}) => {
  const row = {
    id, owner_id: 1, creator: "ann", title: "T", title_key: "t", about: "", license: "CC0-1.0", tags: "[]",
    effects: "[]", tone: "[]", plugin_count: 0, status: "live", odd: 0, fingerprint: `f${id}`, created_at: 0, updated_at: 0, ...more,
  };
  const keys = Object.keys(row);
  it.run(`INSERT INTO presets (${keys}) VALUES (${keys.map(() => "?")})`, ...Object.values(row));
};

test("the migrations apply in order, each on top of the last", () => {
  const files = readdirSync(folder).sort();
  assert.deepEqual(files.map((name) => Number(name.slice(0, 4))), files.map((_, index) => index + 1));
  const database = new DatabaseSync(":memory:");
  for (const file of files) database.exec(readFileSync(new URL(file, folder), "utf8"));
  const tables = (from) =>
    from.prepare("SELECT name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '\\_cf%' ESCAPE '\\' AND name <> 'd1_migrations' ORDER BY name").all();
  // What Wrangler made of them is the same.
  assert.deepEqual(tables(it.database), tables(database));
  assert.deepEqual(it.all("SELECT name FROM d1_migrations ORDER BY id").map((row) => row.name), files);
});

test("the database itself refuses what makes no sense", () => {
  it.run("INSERT INTO accounts (id, workos_user, handle, created_at) VALUES (1, 's', 'ann', 0)");
  preset(1);
  assert.throws(() => preset(2, { fingerprint: "f1" }), /UNIQUE/);
  preset(2, { fingerprint: "f1", status: "draft" });
  assert.throws(() => it.run("UPDATE presets SET status = 'live' WHERE id = 2"), /UNIQUE/);
  assert.throws(() => preset(3, { status: "anything" }), /CHECK/);
  assert.throws(() => preset(3, { license: "mine" }), /CHECK/);
  assert.throws(() => preset(3, { tags: "x" }), /CHECK/);
  assert.throws(() => preset(3, { owner_id: 99 }), /FOREIGN KEY/);
  assert.throws(() => it.run("INSERT INTO packages VALUES (1, ?)", JSON.stringify("x".repeat(70_000))), /CHECK/);
  assert.throws(() => it.run("INSERT INTO accounts (id, workos_user, handle, created_at) VALUES (2, 't', 'ann', 0)"), /UNIQUE/);
  assert.throws(() => it.run("INSERT INTO plugins VALUES ('nope', 'x', 'y')"), /CHECK/);
});

test("every night what is over is thrown away", async () => {
  const now = Date.now();
  it.run("INSERT INTO accounts (id, workos_user, handle, created_at) VALUES (10, 'old', NULL, 1), (11, 'new', NULL, ?), (12, 'kept', 'kept', 1)", now);
  for (const [token, until] of [["a", 1], ["b", now + DAY]]) {
    it.run("INSERT INTO sessions VALUES (?, 12, 'w', ?)", token, until);
    it.run("INSERT INTO codes VALUES (?, 'c', 12, 'w', ?)", token, until);
    it.run("INSERT INTO logins VALUES (?, 'c', 's', 2000, 'v', ?)", token, until);
  }
  it.run("INSERT INTO audit (at, action) VALUES (?, 'old'), (?, 'new')", now - 181 * DAY, now - 179 * DAY);
  it.run("INSERT INTO reports VALUES (1, 11, 'spam', 1, ?), (1, 12, 'spam', 1, ?), (2, 12, 'spam', 1, NULL)", now - 181 * DAY, now - 179 * DAY);
  const ran = await fetch(`${it.url}/cdn-cgi/handler/scheduled`);
  assert.equal(ran.status, 200, await ran.text());
  for (const table of ["sessions", "codes", "logins"]) {
    assert.deepEqual(it.all(`SELECT expires_at > 1 AS good FROM ${table}`).map((row) => row.good), [1], table);
  }
  // Reports nobody dealt with stay.
  assert.deepEqual(it.all("SELECT preset_id, account_id FROM reports ORDER BY preset_id").map((row) => [row.preset_id, row.account_id]), [[1, 12], [2, 12]]);
  assert.deepEqual(it.all("SELECT id FROM accounts WHERE id >= 10 ORDER BY id").map((row) => row.id), [11, 12]);
  assert.deepEqual(it.all("SELECT action FROM audit ORDER BY id").map((row) => row.action), ["new", "tidy"]);
});
