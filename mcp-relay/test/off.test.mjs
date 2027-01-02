import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { serve } from "../dev/serve.mjs";

let off, bare;
before(async () => ([off, bare] = await Promise.all([serve({ vars: { KEY: "only-for-tests", OFF: "1" } }), serve({ vars: {} })])));
after(() => [off, bare].forEach((one) => one?.stop()));

test("switched off or without its secret nobody gets in", async () => {
  for (const { url } of [off, bare]) {
    assert.deepEqual(await (await fetch(`${url}/health`)).json(), { ok: false });
    for (const [method, path] of [["POST", "/pc/new"], ["POST", "/mcp"], ["POST", "/register"], ["GET", "/authorize"]]) {
      assert.equal((await fetch(url + path, { method })).status, 503, path);
    }
  }
});
