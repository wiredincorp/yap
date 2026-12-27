import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { chain, stage } from "./stage.mjs";

// Used up after some hundred requests.
const TEST_READ = 300;
let it, dry;
before(async () => {
  it = await stage({ main: "test/spent.ts", vars: { TEST_READ, TEST_WRITTEN: 1e9, CACHE_SECONDS: 60 } });
  dry = await stage({ main: "test/spent.ts", vars: { TEST_READ: 1e9, TEST_WRITTEN: 40 } });
});
after(() => {
  it?.close();
  dry?.close();
});

test("used up for the day, it says so and leaves the database alone", async () => {
  const token = await it.join("ann");
  const { id } = await it.share(token, chain(1));
  let last, answered = 0;
  for (let index = 0; index < 1500 && last?.status !== 503; index++) {
    last = await it.ask("GET /v1/presets");
    answered++;
  }
  assert(answered > 10, `${answered} answers first`);
  assert.equal(last.status, 503);
  assert.match(last.body.error, /rests for now/);
  const wait = Number(last.headers.get("Retry-After"));
  assert(wait > 0 && wait <= 3600, `${wait} s`);
  // Such an answer must not stay in a cache; the last good one may.
  assert.equal(last.headers.get("Cache-Control"), "no-store");

  const asked = Number(last.headers.get("X-Asked"));
  const many = await Promise.all(Array.from({ length: 40 }, () => it.ask("GET /v1/presets")));
  for (const answer of many) assert.equal(answer.status, 503);
  // Nobody is told to sign in again because of it.
  assert.equal((await it.ask("GET /v1/me", { token })).status, 503);
  assert.equal((await it.ask(`GET /v1/presets/${id}`, { token })).status, 503);
  const end = await it.ask("GET /v1/health");
  assert.equal(end.status, 200);
  assert.equal(Number(end.headers.get("X-Asked")), asked, "asked D1 again");
});

test("with only the writes used up it can still be read", async () => {
  const token = await dry.join("ann");
  let last;
  for (let gain = 1; gain < 10 && last?.status !== 503; gain++) {
    last = await dry.ask("POST /v1/presets", { token, body: chain(gain) });
  }
  assert.equal(last.status, 503);
  assert.match(last.body.error, /rests for now/);
  assert.equal((await dry.ask("GET /v1/presets")).status, 200);
  assert.equal((await dry.ask("GET /v1/me/presets", { token })).status, 200);
});
