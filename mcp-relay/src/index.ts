// The relay behind mcp.yap.rip. AI apps talk MCP and OAuth to it, and it hands
// every call to the PC it is for, over a line that PC holds open. The PC
// decides everything: it asks its user, makes the tokens and checks them. Here
// a token only says which PC it is for.
//
// Nothing is kept but the codes yap shows, for ten minutes at most.
import { appOf, appOfClient, clientId } from "./apps.ts";
import { newPc, pcOf, provenPc } from "./keys.ts";
import { json, page, redirect } from "./pages.ts";
import type { Answer, Question, Silence } from "./pc.ts";

export { Code, Pc } from "./pc.ts";

const MOST_BODY = 1024 * 1024;
/** Without letters and digits that look alike. */
const LETTERS = "ABCDEFGHJKMNPQRSTVWXYZ23456789";

function metadata(at: string): Record<string, unknown> {
  return {
    "/.well-known/oauth-protected-resource": {
      resource: `${at}/mcp`,
      resource_name: "yap",
      authorization_servers: [at],
      scopes_supported: ["yap"],
      bearer_methods_supported: ["header"],
    },
    "/.well-known/oauth-authorization-server": {
      issuer: at,
      authorization_endpoint: `${at}/authorize`,
      token_endpoint: `${at}/token`,
      registration_endpoint: `${at}/register`,
      response_types_supported: ["code"],
      grant_types_supported: ["authorization_code", "refresh_token"],
      token_endpoint_auth_methods_supported: ["none"],
      code_challenge_methods_supported: ["S256"],
      scopes_supported: ["yap"],
      authorization_response_iss_parameter_supported: true,
    },
  };
}

const refuse = (error: string, why: string, status = 400) => json(status, { error, error_description: why });

function bearer(request: Request): string | null {
  return /^bearer +(\S+) *$/i.exec(request.headers.get("authorization") ?? "")?.[1] ?? null;
}

/** The text of a body, or null if it is too long. */
async function body(request: Request): Promise<string | null> {
  if (!request.body) return "";
  const parts: Uint8Array[] = [];
  let size = 0;
  for await (const part of request.body as ReadableStream<Uint8Array>) {
    size += part.length;
    if (size > MOST_BODY) return null;
    parts.push(part);
  }
  return new TextDecoder().decode(await new Blob(parts).arrayBuffer());
}

/** Whoever is in front of the browser. Anyone who comes around Vercel can
 * write what they like here, so this only keeps honest people apart; a code
 * is too long to be guessed either way. */
const visitor = (request: Request) =>
  request.headers.get("x-vercel-forwarded-for") ?? request.headers.get("cf-connecting-ip") ?? "";

async function register(request: Request): Promise<Response> {
  let asked: unknown;
  try {
    asked = JSON.parse((await body(request)) ?? "");
  } catch {
    return refuse("invalid_client_metadata", "that is not JSON");
  }
  const uris = (asked as { redirect_uris?: unknown } | null)?.redirect_uris;
  if (!Array.isArray(uris) || !uris.length || uris.length > 4 || !uris.every((u) => typeof u === "string" && appOf(u))) {
    return refuse("invalid_redirect_uri", "only ChatGPT, Claude and Muse can connect this way");
  }
  return json(201, {
    client_id: clientId(uris),
    redirect_uris: uris,
    token_endpoint_auth_method: "none",
    response_types: ["code"],
    grant_types: ["authorization_code", "refresh_token"],
    scope: "yap",
  });
}

const ASKED = ["response_type", "client_id", "redirect_uri", "code_challenge", "code_challenge_method", "state", "resource", "scope"];

function sendBack(env: Env, back: string, state: string | null, answer: Record<string, string>): Response {
  const to = new URL(back);
  for (const [name, value] of Object.entries({ ...answer, iss: env.PUBLIC })) to.searchParams.set(name, value);
  if (state !== null) to.searchParams.set("state", state);
  return redirect(to);
}

const ours = (env: Env, resource: string | null) =>
  resource === null || resource === `${env.PUBLIC}/mcp` || resource.replace(/\/$/, "") === env.PUBLIC;

/** First the web app sends someone here, who types yap's code. */
async function authorize(request: Request, env: Env, url: URL): Promise<Response> {
  let asked = url.searchParams;
  if (request.method === "POST") {
    const sent = await body(request);
    if (sent === null) return refuse("invalid_request", "that is too long", 413);
    asked = new URLSearchParams(sent);
  }
  const get = (name: string) => asked.get(name);
  const [client, back, state] = [get("client_id") ?? "", get("redirect_uri") ?? "", get("state")];
  const app = appOfClient(client, back);
  if (!app) return page(400, "This can't be connected", "Only ChatGPT, Claude and Muse can connect to yap this way.");
  const challenge = get("code_challenge") ?? "";
  if (get("response_type") !== "code" || get("code_challenge_method") !== "S256" || !/^[\w-]{43}$/.test(challenge)) {
    return sendBack(env, back, state, { error: "invalid_request" });
  }
  if (!ours(env, get("resource"))) return sendBack(env, back, state, { error: "invalid_target" });

  const form = Object.fromEntries(ASKED.flatMap((name) => (get(name) === null ? [] : [[name, get(name)!]])));
  const again = (status: number, title: string, text: string) => page(status, title, text, { form });
  if (request.method === "GET") {
    return again(
      200,
      `Connect ${app} to yap`,
      "On your PC, open yap, then Settings, Appearance, Use yap in another app. Type the code it shows. Never use a code someone sent you.",
    );
  }

  if (!(await env.SIGN_INS.limit({ key: visitor(request) })).success) {
    return again(429, "Too many tries", "Wait a minute, then try again.");
  }
  const code = (get("code") ?? "").toUpperCase().replace(/[^A-Z0-9]/g, "");
  const pc = code.length === 8 ? await env.CODES.getByName(code).take() : null;
  if (!pc) return again(400, "That code doesn't work", "It may be mistyped, used or older than ten minutes. yap can show you a new one.");

  const said = await ask(env, pc, { do: "signIn", client, redirect: back, challenge });
  if (typeof said === "string") return page(503, "yap didn't answer", "Check that yap is open on your PC, then start again from the web app.");
  const { ticket, number, refused } = said;
  if (refused === "paused") return page(429, "Not now", "AI apps are paused in yap on your PC.");
  if (refused === "busy") {
    return page(429, "Not now", "yap was asked too often. Close its window on your PC if one is open, and try again in a few minutes.");
  }
  if (typeof ticket !== "string" || !/^[\w-]{43}$/.test(ticket) || typeof number !== "string" || !/^\d\d$/.test(number)) {
    return sendBack(env, back, state, { error: "server_error" });
  }
  return waiting(pc, { ticket, number, back, state });
}

type Wait = { ticket: string; number: string; back: string; state: string | null };

function waiting(pc: string, { ticket, number, back, state }: Wait): Response {
  const next = new URLSearchParams({ id: `${pc}.${ticket}`, number, back });
  if (state !== null) next.set("state", state);
  return page(200, "Pick this number on your PC", "yap shows a window there. This page goes on by itself.", {
    number,
    next: `/authorize/wait?${next}`,
  });
}

/** Then the page looks every two seconds whether the PC's user agreed. */
async function wait(env: Env, url: URL): Promise<Response> {
  const over = () => page(410, "This sign-in is over", "Start again from the web app.");
  const get = (name: string) => url.searchParams.get(name) ?? "";
  const [id, number, back, state] = [get("id"), get("number"), get("back"), url.searchParams.get("state")];
  const pc = await pcOf(env.KEY!, id);
  const ticket = id.slice(39);
  // The code goes only to a web app that is known, and is worth nothing
  // without the secret that app made up for it.
  if (!pc || !appOf(back) || !/^[\w-]{43}$/.test(ticket) || !/^\d\d$/.test(number)) return over();
  if (!(await env.CALLS.limit({ key: pc })).success) return waiting(pc, { ticket, number, back, state });
  const said = await ask(env, pc, { do: "signedIn", ticket });
  if (typeof said === "string") return over();
  if (said.waiting === true) return waiting(pc, { ticket, number, back, state });
  if (said.denied === true) return sendBack(env, back, state, { error: "access_denied" });
  if (typeof said.code !== "string" || (await pcOf(env.KEY!, said.code)) !== pc) return over();
  return sendBack(env, back, state, { code: said.code });
}

function ask(env: Env, pc: string, question: Question): Promise<Answer | Silence> {
  // A PC that fails here is a PC that didn't answer.
  return env.PCS.getByName(pc).ask(question).catch(() => "broken" as const);
}

/** Hands a call on as it came and its answer back, but only as JSON. */
async function handOn(request: Request, env: Env, pc: string, path: string, sent: string): Promise<Response | Silence> {
  const headers: Record<string, string> = {};
  for (const [name, value] of request.headers) {
    if (["accept", "authorization", "content-type"].includes(name) || name.startsWith("mcp-")) headers[name] = value;
  }
  const said = await ask(env, pc, { do: "http", method: request.method, path, headers, body: sent });
  if (typeof said === "string") return said;
  const { status, type, body: text } = said;
  if (typeof status !== "number" || !Number.isInteger(status) || status < 200 || status > 599 || typeof text !== "string") return "broken";
  if (status === 401) return unauthorized(env);
  if (!text || status === 204 || status === 304) return new Response(null, { status, headers: { "cache-control": "no-store" } });
  // Not as a page, whatever it says it is.
  const plain = typeof type !== "string" || !type.startsWith("application/json");
  return new Response(text, {
    status,
    headers: {
      "content-type": plain ? "text/plain; charset=utf-8" : "application/json",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      "content-security-policy": "default-src 'none'; sandbox",
    },
  });
}

const SILENCE: Record<Silence, string> = {
  away: "yap isn't reachable. Ask the user to open yap on their PC, and to check that web apps are on under Settings, Appearance, Use yap in another app.",
  late: "yap didn't answer in time. If a window on the PC is asking the user something, ask them to look at it, then check what changed before you try again.",
  busy: "yap has too many calls waiting. Try again in a moment.",
  broken: "the answer from yap got lost. Check what changed before you try again.",
};

async function token(request: Request, env: Env): Promise<Response> {
  const sent = await body(request);
  if (sent === null) return refuse("invalid_request", "that is too long", 413);
  const asked = new URLSearchParams(sent);
  const pc = await pcOf(env.KEY!, asked.get("code") ?? asked.get("refresh_token"));
  if (!pc) return refuse("invalid_grant", "this is wrong, used or too old");
  if (!(await env.CALLS.limit({ key: pc })).success) return refuse("slow_down", SILENCE.busy, 429);
  const got = await handOn(request, env, pc, "/token", sent);
  // Not invalid_grant: the PC may only be off, and nobody should have to sign
  // in again for that.
  return typeof got === "string" ? json(503, { error: "temporarily_unavailable", error_description: SILENCE[got] }, { "retry-after": "60" }) : got;
}

function unauthorized(env: Env): Response {
  const where = `${env.PUBLIC}/.well-known/oauth-protected-resource/mcp`;
  return json(401, { error: "sign in first" }, { "www-authenticate": `Bearer resource_metadata="${where}", scope="yap"` });
}

/** What the AI app is told when there is no answer: in MCP's own words, so the
 * agent reads it and can tell its user. */
function silent(why: Silence, sent: string): Response {
  let id: unknown;
  try {
    id = JSON.parse(sent).id;
  } catch {}
  if (typeof id !== "string" && typeof id !== "number") return json(503, { error: SILENCE[why] }, { "retry-after": "60" });
  return json(200, { jsonrpc: "2.0", id, error: { code: -32000, message: SILENCE[why] } });
}

async function mcp(request: Request, env: Env): Promise<Response> {
  const pc = await pcOf(env.KEY!, bearer(request));
  if (!pc) return unauthorized(env);
  const sent = await body(request);
  if (sent === null) return json(413, { error: "that is too long" });
  if (!(await env.CALLS.limit({ key: pc })).success) return silent("busy", sent);
  const got = await handOn(request, env, pc, "/mcp", sent);
  return typeof got === "string" ? silent(got, sent) : got;
}

/** What yap-mcp itself asks for. */
async function fromPc(request: Request, env: Env, url: URL): Promise<Response> {
  const path = url.pathname;
  // Asked at the public address, and answered with the one behind it, which
  // can move without a new version of yap.
  if (path === "/pc/where") return json(200, { line: `${url.protocol === "http:" ? "ws" : "wss"}://${url.host}/pc/line` });
  if (path === "/pc/new") {
    if (!(await env.NEWCOMERS.limit({ key: visitor(request) })).success) return json(429, { error: "too many at once" }, { "retry-after": "60" });
    return json(201, await newPc(env.KEY!));
  }
  const pc = await provenPc(env.KEY!, bearer(request));
  if (!pc) return json(401, { error: "this key isn't known" });
  const stub = env.PCS.getByName(pc);
  if (path === "/pc/line") {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") return json(426, { error: "a WebSocket goes here" });
    return stub.fetch(request);
  }
  // A code is of use only while the PC can be reached.
  if (!(await stub.here())) return json(409, { error: "the PC isn't connected" });
  if (!(await env.NEWCOMERS.limit({ key: pc })).success) return json(429, { error: "too many at once" }, { "retry-after": "60" });
  for (let tries = 0; tries < 3; tries++) {
    // 30 letters go into 240 eight times, and what is over is drawn again.
    let code = "";
    while (code.length < 8) {
      for (const byte of crypto.getRandomValues(new Uint8Array(16))) if (byte < 240 && code.length < 8) code += LETTERS[byte % 30];
    }
    if (await env.CODES.getByName(code).keep(pc)) return json(201, { code: `${code.slice(0, 4)}-${code.slice(4)}`, seconds: 600 });
  }
  return json(503, { error: "no code was free" });
}

async function answer(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname;
  const is = (...methods: string[]) => methods.includes(request.method);
  if (path === "/health" && is("GET")) return json(200, { ok: !!env.KEY && !env.OFF });
  if (env.OFF || !env.KEY) return json(503, { error: "yap's web address is switched off for now" }, { "retry-after": "3600" });
  if (path === "/" && is("GET")) return page(200, "yap for AI apps", `Add ${env.PUBLIC}/mcp as a connector in ChatGPT, Claude or Muse. yap on your PC shows you how.`);
  const known = metadata(env.PUBLIC)[path.replace(/(oauth-protected-resource)\/mcp$/, "$1")];
  if (known && is("GET")) return json(200, known);
  if (path === "/mcp") return mcp(request, env);
  if (path === "/register" && is("POST")) return register(request);
  if (path === "/authorize" && is("GET", "POST")) return authorize(request, env, url);
  if (path === "/authorize/wait" && is("GET")) return wait(env, url);
  if (path === "/token" && is("POST")) return token(request, env);
  if ((path === "/pc/new" || path === "/pc/code") && is("POST")) return fromPc(request, env, url);
  if ((path === "/pc/line" || path === "/pc/where") && is("GET")) return fromPc(request, env, url);
  return json(404, { error: "there is nothing here" });
}

export default {
  async fetch(request, env): Promise<Response> {
    try {
      return await answer(request, env);
    } catch (error) {
      // Only what kind of error: a message could hold what someone sent.
      console.error(error instanceof Error ? error.name : "unknown");
      return json(500, { error: "something went wrong" });
    }
  },
} satisfies ExportedHandler<Env>;
