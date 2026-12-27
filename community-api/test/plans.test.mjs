import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { hash, stage } from "./stage.mjs";

let it;
before(async () => (it = await stage({ main: "test/plans.ts" })));
after(() => it?.close());

test("no query walks through a whole table", async () => {
  it.run("INSERT INTO accounts (id, workos_user, handle, created_at) VALUES (1, 'a', 'ann', 0)");
  it.run(`INSERT INTO presets VALUES (1, 1, 'ann', 'T', 't', '', 'CC0-1.0', '["warm"]', '[]', '[]', 1, 'live', '', 0, 0, 1, 'f', 0, 0)`);
  it.run("INSERT INTO packages VALUES (1, '{}')");
  const popular = btoa('["popular",5,5]');
  for (const [path, uses] of [
    ["", "live_popular"],
    [`?cursor=${popular}`, "live_popular (adds<?)"],
    ["?sort=new", "live_new"],
    ["?sort=name", "live_name"],
    [`?sort=name&cursor=${btoa('["name","a",5]')}`, "live_name (title_key>?)"],
    ["?tag=warm", "live_popular"],
    ["?plugins=some", "live_popular"],
    ["?q=take", "preset_search VIRTUAL TABLE INDEX"],
    ["?q=take&tag=warm&plugins=none&creator=ann", "preset_search VIRTUAL TABLE INDEX"],
    ["?creator=ann", "live_creator (creator=?)"],
    ["/p1", "INTEGER PRIMARY KEY"],
  ]) {
    const answer = await it.ask(`GET /v1/presets${path}`);
    assert.equal(answer.status, 200, path);
    const steps = JSON.parse(decodeURIComponent(answer.headers.get("X-Plans"))).flat();
    assert(steps.some((step) => step.includes(uses)), `${path}: ${steps.join("; ")}`);
    for (const step of steps.filter((step) => step.startsWith("SCAN"))) {
      // Along an index of live presets and with a limit, or over what another
      // query found already.
      const fine = /USING (COVERING )?INDEX live_|VIRTUAL TABLE|^SCAN (w|p|wanted|\(subquery-\d+\)|\(join-\d+\))($| )/.test(step);
      assert(fine, `${path}: ${step}`);
      assert(!/^SCAN p$/.test(step) || steps.some((step) => step.startsWith("CO-ROUTINE") || step.startsWith("MATERIALIZE")), step);
    }
  }
});

test("a moderator's queue reads only what waits", async () => {
  // This Worker only watches single queries, and signing in takes several at once.
  const token = "t".repeat(43);
  it.run("INSERT INTO accounts (id, workos_user, handle, role, created_at) VALUES (9, 'e', 'eve', 'moderator', 0)");
  it.run("INSERT INTO sessions VALUES (?, 9, 'w', ?)", hash(token), Date.now() + 60_000);
  for (const [path, uses] of [
    ["", ["presets_held", "reports_open"]],
    ["/p1", ["audit_preset"]],
  ]) {
    const answer = await it.ask(`GET /v1/moderation${path}`, { token });
    assert.equal(answer.status, 200, path);
    const steps = JSON.parse(decodeURIComponent(answer.headers.get("X-Plans"))).flat();
    for (const index of uses) assert(steps.some((step) => step.includes(index)), `${index}: ${steps.join("; ")}`);
    for (const step of steps.filter((step) => step.startsWith("SCAN"))) {
      assert(/INDEX (presets_held|reports_open)|VIRTUAL TABLE|^SCAN (w|wanted|\(subquery-\d+\)|\(join-\d+\))($| )/.test(step), step);
    }
  }
});
