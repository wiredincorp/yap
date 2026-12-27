// What requests cost in D1 rows, on this PC, with a list as large as asked:
//   node dev/measure.mjs [--presets 100000] [--plans]
// D1 bills rows it looks at, not rows it answers with. "meta" has the count,
// and it is what docs/COMMUNITY-PRESETS.md takes its costs from.
import { execFileSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { chain, stage } from "../test/stage.mjs";
import { here } from "./wrangler.mjs";

const { values } = parseArgs({ options: { presets: { type: "string", default: "100000" }, plans: { type: "boolean" } } });
const it = await stage({ main: values.plans ? "test/plans.ts" : undefined });
try {
  const cargo = join(homedir(), ".cargo", "bin", "cargo");
  const how = ["run", "--quiet", "--package", "yap-community", "--example", "seed"];
  it.database.exec(execFileSync(cargo, how, { cwd: join(here, ".."), maxBuffer: 1 << 28 }).toString());
  const { n, most } = it.get("SELECT count(*) AS n, max(id) AS most FROM presets");
  // The demo's presets over and over, under other IDs, people and dates.
  it.database.exec("BEGIN");
  for (let copy = 1; copy * n < Number(values.presets); copy++) {
    // Whole numbers: SQLite would take plain ones for fractions.
    const [by, person, nth, last] = [copy * (most + 1), copy * 1000, copy, most].map(BigInt);
    it.run("INSERT INTO accounts (id, workos_user, handle, role, banned_at, created_at) SELECT id + ?1, workos_user || '-' || ?1, handle || '-' || ?2, role, NULL, 0 FROM accounts WHERE id < 1000", person, nth);
    it.run(
      `INSERT INTO presets SELECT id + ?1, owner_id + ?2, creator || '-' || ?3, title, title_key, about, license, tags, effects, tone,
        plugin_count, status, note, odd, adds / (1 + (id * 7 + ?3) % 50), revision, fingerprint || '-' || ?3, created_at - ?3 * 1000, updated_at - ?3 * 1000
       FROM presets WHERE id <= ?4`, by, person, nth, last);
    it.run("INSERT INTO preset_tags SELECT tag, preset_id + ? FROM preset_tags WHERE preset_id <= ?", by, last);
    it.run("INSERT INTO preset_plugins SELECT preset_id + ?, position, class_id, name, vendor, version FROM preset_plugins WHERE preset_id <= ?", by, last);
    it.run("INSERT INTO preset_search (rowid, title, words) SELECT rowid + ?, title, words FROM preset_search WHERE rowid <= ?", by, last);
    it.run("INSERT INTO packages SELECT preset_id + ?, package FROM packages WHERE preset_id <= ?", by, last);
  }
  it.database.exec("COMMIT; PRAGMA wal_checkpoint(TRUNCATE)");
  const size = it.get("SELECT (SELECT page_count FROM pragma_page_count) * (SELECT page_size FROM pragma_page_size) AS n").n;
  const presets = it.get("SELECT count(*) AS n FROM presets").n;
  console.log(`${presets} presets, ${(size / 1e6).toFixed(0)} MB, ${Math.round(size / presets)} bytes each\n`);

  const row = (what, { status, read, written, body }, ms) => {
    const page = body.presets ? `${body.presets.length} shown, ${body.total}${body.more ? "+" : ""} counted` : "";
    console.log(`${what.padEnd(34)} ${status} ${String(read).padStart(6)} read ${String(written).padStart(4)} written ${ms.toFixed(0).padStart(5)} ms  ${page}`);
  };
  const ask = async (name, what, how) => {
    const since = performance.now();
    const answer = await it.ask(what, how);
    row(name, answer, performance.now() - since);
    const plans = answer.headers.get("X-Plans");
    for (const plan of plans ? JSON.parse(decodeURIComponent(plans)) : []) console.log(`      ${plan.join("\n      ")}\n`);
    return answer;
  };
  const list = async (name, query) => {
    const first = await ask(name, `GET /v1/presets?${query}`);
    if (first.body.next) await ask(`${name}, next`, `GET /v1/presets?${query}&cursor=${encodeURIComponent(first.body.next)}`);
  };
  await list("popular", "");
  await list("newest", "sort=new");
  await list("by name", "sort=name");
  await list("tag", "tag=warm");
  await list("rare tag", "tag=noisy%20room");
  await list("with plugins", "plugins=some");
  await list("without plugins", "plugins=none");
  await list("tag and plugins", "tag=robot&plugins=some");
  await list("search, common word", "q=radio");
  await list("search, one letter", "q=a");
  await list("search, two words", "q=midnight+ivy");
  await list("search, nothing found", "q=zzzz");
  await list("search and tag", "q=night&tag=dark");
  await list("one creator", "creator=moth-hour");
  await ask("open one", "GET /v1/presets/p1000");

  const token = await it.join("measured");
  const signed = await it.browse("measured at the provider");
  await ask("trade the code for a session", "POST /v1/session", { body: { code: signed.to.searchParams.get("code"), verifier: signed.verifier } });
  await ask("who am I", "GET /v1/me", { token });
  const { id } = (await ask("keep a draft", "POST /v1/presets", { token, body: chain(1.234), headers: { "Idempotency-Key": "k" } })).body;
  await ask("share it", `POST /v1/presets/${id}/publish`, { token, body: { mine: true } });
  await ask("change it", `PUT /v1/presets/${id}`, { token, body: chain(1.235) });
  await ask("own presets", "GET /v1/me/presets", { token });
  await ask("add one", "POST /v1/presets/p1000/adds", { token });
  await ask("add it again", "POST /v1/presets/p1000/adds", { token });
  await ask("report one", "POST /v1/presets/p1000/reports", { token, body: { reason: "spam" } });
  await ask("delete it", `DELETE /v1/presets/${id}`, { token });
  await ask("leave", "DELETE /v1/me", { token });
} finally {
  it.close();
}
