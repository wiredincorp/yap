// A Worker, a database and a sign-in provider for one test file.
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { signature, startProvider } from "../dev/workos.mjs";
import { databaseFile, freePort, migrate, serve } from "../dev/wrangler.mjs";

let guests = 0;
/** A new address each time, so tests don't use up each other's requests. */
export const address = () => `10.${(guests >> 16) & 255}.${(guests >> 8) & 255}.${guests++ & 255}`;
const secret = () => randomBytes(32).toString("base64url");
export const hash = (text) => createHash("sha256").update(text).digest("base64url");

export async function stage({ vars = {}, main } = {}) {
  const folder = mkdtempSync(join(tmpdir(), "yap-community-"));
  migrate(folder);
  const provider = await startProvider({ port: 0 });
  const worker = await serve({ port: await freePort(), folder, main, vars: { WORKOS_API: provider.url, ...vars } });
  const database = new DatabaseSync(databaseFile(folder), { timeout: 5000 });
  database.exec("PRAGMA foreign_keys = ON");

  const it = {
    url: worker.url,
    provider,
    database,
    all: (sql, ...values) => database.prepare(sql).all(...values),
    get: (sql, ...values) => database.prepare(sql).get(...values),
    run: (sql, ...values) => database.prepare(sql).run(...values),
    close() {
      database.close();
      worker.stop();
      provider.close();
      rmSync(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 });
    },

    /** Asks for something: ask("POST /v1/presets", { token, body, headers }). */
    async ask(what, { token, body, headers } = {}) {
      const [method, path] = what.split(" ");
      const response = await fetch(it.url + path, {
        method,
        redirect: "manual",
        headers: {
          "CF-Connecting-IP": address(),
          ...(token && { Authorization: `Bearer ${token}` }),
          ...headers,
        },
        body: body === undefined || typeof body === "string" ? body : JSON.stringify(body),
      });
      const text = await response.text();
      const json = response.headers.get("Content-Type")?.startsWith("application/json");
      const [read, written] = (response.headers.get("X-Rows") ?? "0,0").split(",").map(Number);
      return { status: response.status, headers: response.headers, body: json ? JSON.parse(text) : text, read, written };
    },

    /** Goes through the browser part of signing in; says where that ends. */
    async browse(who, { verifier = secret(), state = secret(), cookies = true } = {}) {
      provider.next = who;
      const query = new URLSearchParams({ challenge: hash(verifier), state, port: "45678" });
      const started = await it.ask(`GET /v1/auth/start?${query}`);
      if (started.status !== 302) return { status: started.status, body: started.body };
      const cookie = started.headers.get("Set-Cookie");
      const next = new URL(started.headers.get("Location"));
      if (next.origin !== provider.url) return { status: started.status, to: next };
      const granted = await fetch(started.headers.get("Location"), { redirect: "manual" });
      const back = new URL(granted.headers.get("Location"));
      const headers = cookies ? { Cookie: cookie.split(";")[0] } : {};
      const callback = `GET ${back.pathname}${back.search}`;
      const finished = await it.ask(callback, { headers });
      const to = finished.headers.get("Location");
      return { status: finished.status, to: to && new URL(to), body: finished.body, verifier, state, cookie, callback, headers };
    },

    /** A message from WorkOS, signed as asked. */
    async event(event, data, { secret = "whsec_local", at = Date.now(), body = JSON.stringify({ id: "event_1", event, data }), headers } = {}) {
      return it.ask("POST /v1/auth/events", { body, headers: { "WorkOS-Signature": signature(body, secret, at), ...headers } });
    },

    /** A token for whoever that is at the provider. */
    async signIn(who) {
      const { to, verifier } = await it.browse(who);
      const code = to.searchParams.get("code");
      const session = await it.ask("POST /v1/session", { body: { code, verifier } });
      return session.body.token;
    },

    async join(name) {
      const token = await it.signIn(`${name} at the provider`);
      const named = await it.ask("PUT /v1/me", { token, body: { handle: name } });
      if (named.status !== 200) throw new Error(`${name}: ${named.body.error}`);
      return token;
    },

    /** Keeps a preset and shares it. */
    async share(token, body) {
      const { id } = (await it.ask("POST /v1/presets", { token, body })).body;
      const shared = await it.ask(`POST /v1/presets/${id}/publish`, { token, body: { mine: true } });
      return { id, ...shared };
    },
  };
  return it;
}

/** A package with one gain, which is all that makes it differ. */
export const chain = (gain, more = {}) => ({
  format: "yap.community-preset",
  version: 1,
  title: "Night radio",
  about: "Low and close",
  tags: ["radio", "warm"],
  license: "CC0-1.0",
  creator: "me",
  chain: { effects: [{ kind: "gain", gainDb: gain }] },
  ...more,
});
