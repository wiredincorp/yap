// Signing in with WorkOS AuthKit, and who a request is from.
//
// The app opens /v1/auth/start in the system browser. The Worker sends the
// person on to AuthKit's page, checks what WorkOS says, and hands a code to the
// app at 127.0.0.1, good once and for a minute. Only the app that began can use
// it: it has to show what the challenge was made from (PKCE, RFC 7636 and
// 8252). What the app then keeps is a random token of ours; it never sees one
// of WorkOS, and the Worker keeps neither those nor an email.
// docs/WORKOS-AUTHKIT.md has WorkOS's own pages on all of this.
import { type Database, audit, isDouble, randomId, randomToken, sha256, sql } from "./database.ts";
import { No, fields, text } from "./http.ts";
import { checkHandle } from "./rules.ts";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const LOGIN_LASTS = 10 * MINUTE;
const CODE_LASTS = MINUTE;
const SESSION_LASTS = 90 * DAY;
const COOKIE = "yap_login";
/** How old a message from WorkOS may be, so none can be sent again later. */
const EVENT_LASTS = 5 * MINUTE;

export interface Person {
  id: number;
  handle: string | null;
  role: string;
}

interface Provider {
  issuer: string;
  authorization_endpoint: string;
  token_endpoint: string;
  jwks_uri: string;
}

/**
 * Online it needs both secrets as well: without them who leaves would stay at
 * WorkOS, and who is signed out there would stay signed in here. And it needs
 * an address for people whose preset was taken down, or who found their own.
 */
export const canSignIn = (env: Env) =>
  Boolean(env.WORKOS_CLIENT_ID && (env.PLACE === "local" || (env.WORKOS_API_KEY && env.WORKOS_WEBHOOK_SECRET && env.CONTACT)));

const providers = new Map<string, { provider: Provider; until: number }>();

/** Asks WorkOS, only over HTTPS except for the test's stand-in on this PC. */
async function ask(env: Env, address: string | URL, init?: RequestInit): Promise<Response> {
  const url = new URL(address);
  if (url.protocol !== "https:" && !(env.PLACE === "local" && url.hostname === "127.0.0.1")) {
    throw new Error("WorkOS has to be asked over HTTPS");
  }
  return fetch(url, { ...init, redirect: "manual", signal: AbortSignal.timeout(10_000) });
}

async function read<T>(response: Response): Promise<T> {
  if (!response.ok) throw new Error(`WorkOS answered ${response.status}`);
  return response.json();
}

/** Where WorkOS does what for this client, and what it calls itself in tokens. */
async function provider(env: Env, now: number): Promise<Provider> {
  const address = new URL(`/user_management/${env.WORKOS_CLIENT_ID}/.well-known/openid-configuration`, env.WORKOS_API);
  const kept = providers.get(address.href);
  if (kept && kept.until > now) return kept.provider;
  const found = await read<Provider>(await ask(env, address));
  providers.set(address.href, { provider: found, until: now + 60 * MINUTE });
  return found;
}

const isToken = (text: string | null): text is string => !!text && /^[\w-]{43}$/.test(text);

/** Where the provider sends the browser back to. */
const callback = (request: Request) => new URL("/v1/auth/callback", request.url).href;

const cookie = (env: Env, value: string, seconds: number) =>
  `${COOKIE}=${value}; Path=/v1/auth; Max-Age=${seconds}; HttpOnly; SameSite=Lax${env.PLACE === "local" ? "" : "; Secure"}`;

const redirect = (to: URL, cookie: string) =>
  new Response(null, {
    status: 302,
    headers: {
      Location: to.href,
      "Cache-Control": "no-store",
      "Referrer-Policy": "no-referrer",
      "Set-Cookie": cookie,
    },
  });

/** Back to the app: always this PC, and never an address from a request. */
const toApp = (port: number, state: string, says: Record<string, string>) =>
  new URL(`http://127.0.0.1:${port}/?${new URLSearchParams({ state, ...says })}`);

/** GET /v1/auth/start?challenge&state&port */
export async function start(db: Database, env: Env, request: Request, now: number): Promise<Response> {
  if (!canSignIn(env)) throw new No(503, "Signing in isn't set up yet.");
  const asked = new URL(request.url).searchParams;
  const [challenge, appState, port] = [asked.get("challenge"), asked.get("state"), Number(asked.get("port"))];
  const portFits = Number.isInteger(port) && port >= 1024 && port <= 65535;
  if (!isToken(challenge) || !isToken(appState) || !portFits) {
    throw new No(400, "Start from yap.");
  }
  let at: Provider;
  try {
    at = await provider(env, now);
  } catch (error) {
    console.error({ what: "sign in", error: String(error) });
    return redirect(toApp(port, appState, { error: "failed" }), cookie(env, "", 0));
  }
  const [state, verifier] = [randomToken(), randomToken()];
  await db.run(
    sql`INSERT INTO logins (state_hash, challenge, app_state, port, verifier, expires_at)
      VALUES (${await sha256(state)}, ${challenge}, ${appState}, ${port}, ${verifier}, ${now + LOGIN_LASTS})`,
  );
  const to = new URL(at.authorization_endpoint);
  for (const [key, value] of Object.entries({
    response_type: "code",
    client_id: env.WORKOS_CLIENT_ID,
    redirect_uri: callback(request),
    // AuthKit's own page, where passkeys work, and not one way to sign in.
    provider: "authkit",
    state,
    code_challenge: await sha256(verifier),
    code_challenge_method: "S256",
  })) {
    to.searchParams.set(key, value);
  }
  // The browser that comes back has to be the one that went.
  return redirect(to, cookie(env, state, LOGIN_LASTS / 1000));
}

interface Login {
  challenge: string;
  app_state: string;
  port: number;
  verifier: string;
  expires_at: number;
}

/** GET /v1/auth/callback?code&state */
export async function finish(db: Database, env: Env, request: Request, now: number): Promise<Response> {
  if (!canSignIn(env)) throw new No(503, "Signing in isn't set up yet.");
  const asked = new URL(request.url).searchParams;
  const state = asked.get("state");
  const cookies = (request.headers.get("Cookie") ?? "").split(/;\s*/);
  const login =
    isToken(state) && cookies.includes(`${COOKIE}=${state}`)
      ? await db.first<Login>(
          sql`DELETE FROM logins WHERE state_hash = ${await sha256(state)}
            RETURNING challenge, app_state, port, verifier, expires_at`,
        )
      : undefined;
  if (!login || login.expires_at <= now) throw new No(400, "That took too long. Start again from yap.");
  let says: Record<string, string>;
  try {
    const code = asked.get("code");
    if (!code) throw new No(400, "refused");
    const { user, session } = await identify(env, login, code, now);
    const account = await enter(db, user, now);
    const own = randomToken();
    await db.batch([
      sql`INSERT INTO codes (code_hash, challenge, account_id, workos_session, expires_at)
        VALUES (${await sha256(own)}, ${login.challenge}, ${account}, ${session}, ${now + CODE_LASTS})`,
      audit(now, account, "sign in"),
    ]);
    says = { code: own };
  } catch (error) {
    if (!(error instanceof No)) console.error({ what: "sign in", error: String(error) });
    says = { error: error instanceof No ? error.message : "failed" };
  }
  return redirect(toApp(login.port, login.app_state, says), cookie(env, "", 0));
}

const isUser = (id: unknown): id is string => typeof id === "string" && /^user_\w{10,64}$/.test(id);
const isSession = (id: unknown): id is string => typeof id === "string" && /^session_\w{10,64}$/.test(id);

/** Trades WorkOS's code for who it is, and checks that it says so. */
async function identify(env: Env, login: Login, code: string, now: number) {
  const at = await provider(env, now);
  const asked = {
    grant_type: "authorization_code",
    client_id: env.WORKOS_CLIENT_ID,
    // On a PC the verifier alone does, as for any client without a secret.
    client_secret: env.WORKOS_API_KEY,
    code,
    code_verifier: login.verifier,
  };
  const answer = await read<{ access_token?: string; user?: { id?: string }; impersonator?: unknown }>(
    await ask(env, at.token_endpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(asked),
    }),
  );
  const claims = await verify(env, at, String(answer.access_token ?? ""));
  const { sub: user, sid: session } = claims;
  // WorkOS puts no "aud" in these; the client is what binds them to yap.
  const right =
    claims.iss === at.issuer &&
    claims.client_id === env.WORKOS_CLIENT_ID &&
    Number(claims.exp) * 1000 > now - MINUTE &&
    Number(claims.iat) * 1000 < now + MINUTE &&
    user === answer.user?.id;
  if (!right || !isUser(user) || !isSession(session)) throw new Error("the token is not for this sign-in");
  // Someone at WorkOS's dashboard being that person: not to share in their name.
  if (claims.act || answer.impersonator) throw new No(403, "refused");
  return { user, session };
}

const decode = (part: string) => Uint8Array.fromBase64(part, { alphabet: "base64url" });
const parse = (part: string) => JSON.parse(new TextDecoder().decode(decode(part)));

/** The claims of a JWT signed with one of WorkOS's keys for this client. */
async function verify(env: Env, at: Provider, token: string): Promise<Record<string, unknown>> {
  const [head, claims, signature, ...rest] = token.split(".");
  if (!head || !claims || !signature || rest.length) throw new Error("there is no token");
  const { alg, kid } = parse(head);
  // Only what WorkOS uses; "none" and shared keys are out.
  if (alg !== "RS256") throw new Error("the token is signed in another way");
  const { keys } = await read<{ keys: (JsonWebKey & { kid?: string })[] }>(await ask(env, at.jwks_uri));
  const jwk = keys.find((key) => key.kid === kid && key.kty === "RSA");
  if (!jwk) throw new Error("the token's key is not one of WorkOS's");
  const how = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };
  const key = await crypto.subtle.importKey("jwk", { kty: "RSA", n: jwk.n, e: jwk.e }, how, false, ["verify"]);
  const signed = new TextEncoder().encode(`${head}.${claims}`);
  if (!(await crypto.subtle.verify(how, key, decode(signature), signed))) {
    throw new Error("the token's signature is wrong");
  }
  return parse(claims);
}

/** The account of whoever signed in, made if there is none. */
async function enter(db: Database, user: string, now: number): Promise<number> {
  await db.run(
    sql`INSERT INTO accounts (id, workos_user, created_at) VALUES (${randomId()}, ${user}, ${now})
      ON CONFLICT (workos_user) DO NOTHING`,
  );
  const account = await db.first<{ id: number; banned_at: number | null }>(
    sql`SELECT id, banned_at FROM accounts WHERE workos_user = ${user}`,
  );
  if (!account || account.banned_at !== null) throw new No(403, "banned");
  return account.id;
}

/** POST /v1/session {code, verifier} */
export async function session(db: Database, request: Request, now: number) {
  const { code, verifier } = await fields(request);
  const kept =
    typeof code === "string" && isToken(code)
      ? await db.first<{ challenge: string; account_id: number; workos_session: string; expires_at: number }>(
          sql`DELETE FROM codes WHERE code_hash = ${await sha256(code)}
            RETURNING challenge, account_id, workos_session, expires_at`,
        )
      : undefined;
  const proven = typeof verifier === "string" && isToken(verifier) && kept?.challenge === (await sha256(verifier));
  if (!kept || !proven || kept.expires_at <= now) throw new No(401, "That didn't work. Sign in again.");
  const token = randomToken();
  await db.run(
    sql`INSERT INTO sessions (token_hash, account_id, workos_session, expires_at)
      VALUES (${await sha256(token)}, ${kept.account_id}, ${kept.workos_session}, ${now + SESSION_LASTS})`,
  );
  const person = await db.first<Person>(sql`SELECT id, handle, role FROM accounts WHERE id = ${kept.account_id}`);
  return { token, handle: person?.handle ?? null };
}

const bearer = (request: Request) => /^Bearer ([\w-]{43})$/.exec(request.headers.get("Authorization") ?? "")?.[1];

/** Who a request is from; nobody if it has no token. */
export async function person(db: Database, request: Request, now: number): Promise<Person | undefined> {
  if (!request.headers.has("Authorization")) return undefined;
  const token = bearer(request);
  const found =
    token &&
    (await db.first<Person>(
      sql`SELECT a.id, a.handle, a.role FROM sessions AS s JOIN accounts AS a ON a.id = s.account_id
        WHERE s.token_hash = ${await sha256(token)} AND s.expires_at > ${now} AND a.banned_at IS NULL`,
    ));
  if (!found) throw new No(401, "Sign in again.");
  return found;
}

/**
 * DELETE /v1/session. "end" is WorkOS's session, which the browser still has:
 * the app opens /v1/auth/end with it, or the next one here would be them.
 */
export async function signOut(db: Database, request: Request) {
  const token = bearer(request);
  const ended =
    token &&
    (await db.first<{ workos_session: string }>(
      sql`DELETE FROM sessions WHERE token_hash = ${await sha256(token)} RETURNING workos_session`,
    ));
  return ended ? { end: ended.workos_session } : {};
}

/** GET /v1/auth/end?session: ends WorkOS's session, which only a browser can. */
export function end(env: Env, request: Request): Response {
  const session = new URL(request.url).searchParams.get("session");
  if (!canSignIn(env) || !isSession(session)) throw new No(400, "Start from yap.");
  const to = new URL("/user_management/sessions/logout", env.WORKOS_API);
  to.searchParams.set("session_id", session);
  to.searchParams.set("return_to", new URL("/v1/auth/ended", request.url).href);
  return redirect(to, cookie(env, "", 0));
}

/** GET /v1/auth/ended */
export const ended = () =>
  new Response(
    `<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>yap</title>
<style>:root{color-scheme:light dark}body{font:16px system-ui;margin:25vh auto;max-width:24rem;padding:0 1rem;text-align:center}</style>
<p>You're signed out. You can close this page and go back to yap.</p>`,
    {
      headers: {
        "Content-Type": "text/html; charset=utf-8",
        "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'",
        "Cache-Control": "no-store",
        "Referrer-Policy": "no-referrer",
        "X-Content-Type-Options": "nosniff",
      },
    },
  );

/** Whether WorkOS sent this, and just now. */
async function isFromWorkos(env: Env, request: Request, body: string, now: number): Promise<boolean> {
  const [, at, signature] = /^t=(\d{1,16}),\s*v1=([0-9a-f]{64})$/.exec(request.headers.get("WorkOS-Signature") ?? "") ?? [];
  if (!at || !signature || Math.abs(now - Number(at)) > EVENT_LASTS) return false;
  const bytes = (text: string) => new TextEncoder().encode(text);
  const how = { name: "HMAC", hash: "SHA-256" };
  const key = await crypto.subtle.importKey("raw", bytes(env.WORKOS_WEBHOOK_SECRET!), how, false, ["verify"]);
  return crypto.subtle.verify("HMAC", key, Uint8Array.fromHex(signature), bytes(`${at}.${body}`));
}

/**
 * POST /v1/auth/events: WorkOS says that someone was signed out or deleted
 * there. The same one twice changes nothing. Gives the presets that went.
 */
export async function hear(db: Database, env: Env, request: Request, now: number): Promise<number[]> {
  if (!env.WORKOS_WEBHOOK_SECRET) throw new No(404, "There is nothing there.");
  const body = await text(request);
  if (!(await isFromWorkos(env, request, body, now))) throw new No(401, "That isn't from WorkOS.");
  const { event, data } = JSON.parse(body) as { event?: string; data?: { id?: string } };
  if (event === "session.revoked" && isSession(data?.id)) {
    await db.run(sql`DELETE FROM sessions WHERE workos_session = ${data.id}`);
  }
  if (event === "user.deleted" && isUser(data?.id)) {
    const account = await db.first<{ id: number }>(sql`SELECT id FROM accounts WHERE workos_user = ${data.id}`);
    if (account) return forget(db, account.id, now);
  }
  return [];
}

/** PUT /v1/me {handle}: a new person's name, which then stays. */
export async function name(db: Database, request: Request, me: Person, now: number) {
  if (me.handle) throw new No(409, "You have a name already.");
  const { handle } = await fields(request);
  const wanted = typeof handle === "string" ? handle : "";
  checkHandle(wanted);
  const taken = new No(409, "That name is taken.");
  try {
    const [changed] = await db.batch([
      sql`UPDATE accounts SET handle = ${wanted} WHERE id = ${me.id} AND handle IS NULL
        AND NOT EXISTS (SELECT 1 FROM retired_handles WHERE handle = ${wanted})`,
      audit(now, me.id, "name"),
    ]);
    if (!changed!.meta.changes) throw taken;
  } catch (error) {
    throw isDouble(error, "accounts.handle") ? taken : error;
  }
  return { handle: wanted };
}

/** Deletes someone at WorkOS. Whether they are gone there. */
async function erase(env: Env, user: string): Promise<boolean> {
  if (!env.WORKOS_API_KEY) return true;
  const headers = { Authorization: `Bearer ${env.WORKOS_API_KEY}` };
  const gone = await ask(env, new URL(`/user_management/users/${user}`, env.WORKOS_API), {
    method: "DELETE",
    headers,
  }).catch(() => undefined);
  if (gone?.ok || gone?.status === 404) return true;
  console.error({ what: "leave", workos: gone?.status ?? 0 });
  return false;
}

/** Every night: who signed in long ago and never picked a name is forgotten. */
export async function tidy(db: Database, env: Env, now: number) {
  const nameless = sql`handle IS NULL AND banned_at IS NULL`;
  const late = await db.all<{ id: number; workos_user: string }>(
    sql`SELECT id, workos_user FROM accounts INDEXED BY accounts_nameless
      WHERE ${nameless} AND created_at <= ${now - 90 * DAY} ORDER BY created_at LIMIT 40`,
  );
  const gone: number[] = [];
  for (const { id, workos_user } of late) if (await erase(env, workos_user)) gone.push(id);
  // Who is still at WorkOS gets another try tomorrow.
  if (gone.length) {
    await db.run(sql`DELETE FROM accounts WHERE ${nameless} AND id IN (SELECT value FROM json_each(${JSON.stringify(gone)}))`);
  }
}

/**
 * DELETE /v1/me: the person and everything of theirs, first at WorkOS, which
 * has their email. If that fails nothing is gone yet, and they can try again.
 */
export async function leave(db: Database, env: Env, me: Person, now: number): Promise<number[]> {
  const { workos_user } = (await db.first<{ workos_user: string }>(
    sql`SELECT workos_user FROM accounts WHERE id = ${me.id}`,
  ))!;
  if (!(await erase(env, workos_user))) {
    throw new No(503, "Your account can't be deleted right now. Nothing is gone; try again later.");
  }
  return forget(db, me.id, now);
}

/** Deletes an account, and says which presets went with it. */
async function forget(db: Database, account: number, now: number): Promise<number[]> {
  const theirs = await db.all<{ id: number }>(sql`SELECT id FROM presets WHERE owner_id = ${account}`);
  await db.batch([
    sql`INSERT OR IGNORE INTO retired_handles (handle, at)
      SELECT handle, ${now} FROM accounts WHERE id = ${account} AND handle IS NOT NULL`,
    sql`DELETE FROM accounts WHERE id = ${account}`,
    audit(now, null, "leave"),
  ]);
  return theirs.map((preset) => preset.id);
}
