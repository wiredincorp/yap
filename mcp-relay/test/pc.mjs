// A stand-in for yap-mcp: connects to the relay, and answers as it is told.
import { createHash } from "node:crypto";

export const BACK = "https://claude.ai/api/mcp/auth_callback";
export const AT = "https://mcp.yap.rip";
export const VERIFIER = "a-verifier-that-is-at-least-43-characters-long-000";
export const CHALLENGE = createHash("sha256").update(VERIFIER).digest("base64url");
export const TICKET = "t".repeat(43);

let pcs = 0;
export async function connect(url, answer, given) {
  const { pc, key } = given ?? (await (await fetch(`${url}/pc/new`, { method: "POST", headers: { "x-vercel-forwarded-for": `198.51.100.${++pcs}` } })).json());
  const proof = { authorization: `Bearer ${pc}.${key}` };
  const where = await (await fetch(`${url}/pc/where`)).json();
  const line = new WebSocket(where.line, { headers: proof });
  const asked = [];
  const closed = new Promise((done) => line.addEventListener("close", (e) => done(e.code)));
  line.addEventListener("message", async ({ data }) => {
    const question = JSON.parse(data);
    asked.push(question);
    const said = await answer(question);
    if (said !== undefined) line.send(JSON.stringify({ ...said, id: question.id }));
  });
  await new Promise((done, fail) => {
    line.addEventListener("open", done);
    line.addEventListener("error", () => fail(new Error("the PC can't connect")));
  });
  return {
    pc, key, proof, asked, line, closed,
    code: async () => (await (await fetch(`${url}/pc/code`, { method: "POST", headers: proof })).json()).code,
    call: (body, token = `${pc}.secret`, more = {}) =>
      fetch(`${url}/mcp`, {
        method: "POST",
        headers: { authorization: `Bearer ${token}`, "content-type": "application/json", accept: "application/json, text/event-stream", ...more },
        body: typeof body === "string" ? body : JSON.stringify(body),
      }),
  };
}

let visitors = 0;
/** What a browser does: each one from an address of its own. */
export function browser(url) {
  const from = { "x-vercel-forwarded-for": `192.0.2.${++visitors}` };
  const ask = async (path, init = {}) => {
    const got = await fetch(new URL(path, url), { redirect: "manual", ...init, headers: { ...from, ...init.headers } });
    return { status: got.status, headers: got.headers, text: await got.text(), to: got.headers.get("location") && new URL(got.headers.get("location")) };
  };
  return { ask, type: (fields) => ask("/authorize", { method: "POST", body: new URLSearchParams(fields) }) };
}

export const register = async (url, redirect_uris = [BACK]) => {
  const got = await fetch(`${url}/register`, { method: "POST", body: JSON.stringify({ redirect_uris }) });
  return { status: got.status, body: await got.json() };
};

export const asking = (client_id, more = {}) => ({
  response_type: "code", client_id, redirect_uri: BACK, code_challenge: CHALLENGE, code_challenge_method: "S256", state: "s&1", resource: `${AT}/mcp`, ...more,
});
