// Stands in for WorkOS in tests on this PC, where anyone can be anyone: the
// parts of its API the Worker uses, answering in the same shapes.
import { createHash, createHmac, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { createServer } from "node:http";

const base64url = (value) => Buffer.from(value).toString("base64url");
const pair = () => generateKeyPairSync("rsa", { modulusLength: 2048 });
/** An ID as WorkOS has them, always the same for the same person. */
const idOf = (kind, text) => `${kind}_${createHash("sha256").update(text).digest("hex").slice(0, 26).toUpperCase()}`;
export const userOf = (who) => idOf("user", who);

/** The header WorkOS signs an event with. */
export const signature = (body, secret, at = Date.now()) =>
  `t=${at}, v1=${createHmac("sha256", secret).update(`${at}.${body}`).digest("hex")}`;

/** Starts it. Tests set `next` to skip its page, and `spoil` to lie. */
export async function startProvider({ port = 8799, client = "client_local", key: apiKey = "sk_test_local" } = {}) {
  const key = pair();
  const codes = new Map();
  const it = { next: undefined, spoil: undefined, down: false, asked: [], traded: [], ended: [], deleted: [], close: () => server.close() };

  const server = createServer(async (request, response) => {
    const url = new URL(request.url, it.url);
    const issuer = `${it.url}/user_management/${client}`;
    const send = (status, body, headers = {}) => {
      const json = typeof body !== "string";
      response.writeHead(status, { "Content-Type": json ? "application/json" : "text/html; charset=utf-8", ...headers });
      response.end(json ? JSON.stringify(body) : body);
    };
    const grant = (who, asked) => {
      const back = new URL(asked.get("redirect_uri"));
      back.searchParams.set("state", asked.get("state"));
      if (who) {
        const code = randomBytes(16).toString("hex");
        codes.set(code, { who, asked });
        back.searchParams.set("code", code);
      } else {
        back.searchParams.set("error", "access_denied");
      }
      send(302, "", { Location: back.href });
    };
    const [, user] = /^\/user_management\/users\/(user_\w+)$/.exec(url.pathname) ?? [];
    if (request.method === "DELETE" && user) {
      if (it.down) return send(500, { message: "down" });
      if (request.headers.authorization !== `Bearer ${apiKey}`) return send(401, { message: "Unauthorized" });
      if (it.deleted.includes(user)) return send(404, { code: "entity_not_found" });
      it.deleted.push(user);
      return send(202, "");
    }
    switch (`${request.method} ${url.pathname}`) {
      case `GET /user_management/${client}/.well-known/openid-configuration`:
        return send(200, {
          issuer,
          authorization_endpoint: `${it.url}/user_management/authorize`,
          token_endpoint: `${it.url}/user_management/authenticate`,
          response_types_supported: ["code"],
          jwks_uri: `${it.url}/sso/jwks/${client}`,
        });
      case `GET /sso/jwks/${client}`:
        return send(200, { keys: [{ ...key.publicKey.export({ format: "jwk" }), kid: "local", use: "sig", alg: "RS256" }] });
      case "GET /user_management/authorize": {
        const asked = url.searchParams;
        const right =
          asked.get("client_id") === client &&
          asked.get("response_type") === "code" &&
          asked.get("provider") === "authkit" &&
          asked.get("code_challenge_method") === "S256" &&
          /^http:\/\/127\.0\.0\.1:\d+\/v1\/auth\/callback$/.test(asked.get("redirect_uri") ?? "");
        if (!right) return send(400, "<p>That isn't yap's test service.</p>");
        it.asked.push(Object.fromEntries(asked));
        if (it.next !== undefined) return grant(it.next, asked);
        const who = asked.get("who");
        if (who !== null) return grant(who.trim(), asked);
        const kept = [...asked]
          .map(([name, value]) => `<input type=hidden name="${name}" value="${value.replace(/[&"<]/g, (c) => `&#${c.charCodeAt()};`)}">`)
          .join("");
        return send(
          200,
          `<!doctype html><meta name=viewport content="width=device-width"><title>Test sign-in</title>
          <style>body{font:16px system-ui;max-width:22rem;margin:20vh auto;padding:0 1rem}input,button{font:inherit;padding:.5rem;margin:.5rem 0}</style>
          <h1>Test sign-in</h1><p>Only on this PC, and not WorkOS. Whoever you say you are, you are.</p>
          <form>${kept}<label>Who are you?<br><input name=who value=me autofocus></label> <button>Sign in</button></form>`,
        );
      }
      case "POST /user_management/authenticate": {
        let body = "";
        for await (const part of request) body += part;
        const form = JSON.parse(body);
        it.traded.push(form);
        const kept = codes.get(form.code);
        codes.delete(form.code);
        const proof = createHash("sha256").update(form.code_verifier ?? "").digest("base64url");
        const secret = form.client_secret === undefined || form.client_secret === apiKey;
        if (!kept || !secret || form.client_id !== client || proof !== kept.asked.get("code_challenge")) {
          return send(400, { error: "invalid_grant", error_description: "Invalid code verifier." });
        }
        const now = Math.floor(Date.now() / 1000);
        const id = userOf(kept.who);
        const claims = { iss: issuer, sub: id, client_id: client, sid: idOf("session", form.code), jti: form.code, iat: now, auth_time: now, exp: now + 300 };
        const head = { alg: "RS256", kid: "local" };
        const answer = { user: { object: "user", id, email: `${kept.who}@example.com` }, refresh_token: "unused", authentication_method: "Passkey" };
        let from = key.privateKey;
        if (it.spoil === "client") claims.client_id = "client_other";
        if (it.spoil === "issuer") claims.iss = `${it.url}/user_management/client_other`;
        if (it.spoil === "late") claims.exp = now - 3600;
        if (it.spoil === "early") claims.iat = now + 3600;
        if (it.spoil === "user") claims.sub = userOf("someone else");
        if (it.spoil === "nobody") claims.sub = answer.user.id = "";
        if (it.spoil === "session") delete claims.sid;
        if (it.spoil === "impersonated") claims.act = { sub: "admin@example.com" };
        if (it.spoil === "signature") from = pair().privateKey;
        if (it.spoil === "key") head.kid = "another";
        if (it.spoil === "unsigned") head.alg = "none";
        const text = `${base64url(JSON.stringify(head))}.${base64url(JSON.stringify(claims))}`;
        const signed = it.spoil === "unsigned" ? "AA" : base64url(sign("sha256", Buffer.from(text), from));
        return send(200, { ...answer, access_token: `${text}.${signed}` });
      }
      case "GET /user_management/sessions/logout":
        it.ended.push(url.searchParams.get("session_id"));
        return send(302, "", { Location: url.searchParams.get("return_to") });
      default:
        return send(404, { error: "not found" });
    }
  });
  await new Promise((done, failed) => {
    server.once("error", failed);
    server.listen(port, "127.0.0.1", done);
  });
  it.url = `http://127.0.0.1:${server.address().port}`;
  return it;
}
