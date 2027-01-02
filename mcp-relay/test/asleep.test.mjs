import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { serve } from "../dev/serve.mjs";
import { connect } from "./pc.mjs";

let it;
before(async () => (it = await serve()));
after(() => it?.stop());

// Ten quiet seconds and the relay forgets everything about a PC but its line.
test("a PC that was quiet for a while is still reached", async () => {
  const pc = await connect(it.url, (q) => ({ status: 200, type: "application/json", body: q.body }));
  await new Promise((next) => setTimeout(next, 13_000));
  assert.deepEqual(await (await pc.call({ id: 1 })).json(), { id: 1 });
  assert.match(await pc.code(), /-/);
  pc.line.close();
});
