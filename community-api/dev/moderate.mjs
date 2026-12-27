// For moderators, until yap has a page for it:
//   node dev/moderate.mjs [--at http://127.0.0.1:8798] [--no-browser]
// Signs in through the browser the way yap does. The session is only in this
// program's memory, and ends with it.
import { spawn } from "node:child_process";
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";
import { createInterface } from "node:readline";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: { at: { type: "string", default: "http://127.0.0.1:8798" }, "no-browser": { type: "boolean" } },
});
const service = new URL(values.at);
if (service.protocol !== "https:" && !(service.protocol === "http:" && service.hostname === "127.0.0.1")) {
  throw new Error("--at takes https://… or http://127.0.0.1:port");
}

const HELP = `list                      what waits, the oldest first
show p123                 all of one, and what was done about it before
restore p123              it's fine: back in the list (a draft stays a draft)
remove p123 <reason>      take it down; its creator reads the reason
ban p123 <reason>         its creator is out, and everything they shared is gone
quit
Reasons: stolen, offensive, loud, spam, other`;

/** Other people's text, without anything a terminal would act on. */
const plain = (text) => String(text).replace(/[\p{Cc}\p{Cf}]/gu, "?");
const secret = () => randomBytes(32).toString("base64url");

function browse(url) {
  if (values["no-browser"]) return console.log(`Open: ${url}`);
  const [program, ...how] = { win32: ["rundll32", "url.dll,FileProtocolHandler"], darwin: ["open"] }[process.platform] ?? ["xdg-open"];
  spawn(program, [...how, url.href], { stdio: "ignore", detached: true }).unref();
}

let token;
async function ask(method, path, body) {
  const response = await fetch(new URL(path, service), {
    method,
    redirect: "error",
    headers: { ...(token && { Authorization: `Bearer ${token}` }) },
    body: body && JSON.stringify(body),
  });
  const answer = await response.json();
  if (!response.ok) throw new Error(plain(answer.error ?? response.status));
  return answer;
}

/** The browser's answer comes to 127.0.0.1, and has to have our state. */
async function signIn() {
  const [verifier, state] = [secret(), secret()];
  const code = await new Promise((done, failed) => {
    const server = createServer((request, response) => {
      const asked = new URL(request.url, "http://127.0.0.1").searchParams;
      const said = Buffer.from(asked.get("state") ?? "");
      if (said.length !== state.length || !timingSafeEqual(said, Buffer.from(state))) {
        return response.writeHead(404).end();
      }
      response.writeHead(200, { "Content-Type": "text/plain", Connection: "close" }).end("You can close this page.");
      server.close();
      clearTimeout(late);
      if (asked.get("code")) done(asked.get("code"));
      else failed(new Error("Signing in didn't work."));
    }).listen(0, "127.0.0.1", () => {
      const url = new URL("/v1/auth/start", service);
      const challenge = createHash("sha256").update(verifier).digest("base64url");
      url.search = new URLSearchParams({ challenge, state, port: server.address().port });
      browse(url);
    });
    const late = setTimeout(() => (server.close(), failed(new Error("Nobody signed in."))), 10 * 60_000);
  });
  const session = await ask("POST", "/v1/session", { code, verifier });
  token = session.token;
  return session.handle;
}

const counts = (reports) => Object.entries(reports).map(([reason, count]) => `${count} ${reason}`).join(", ") || "no reports";
/** What was on the screen when someone decided. */
const seen = new Map();

const commands = {
  help: () => console.log(HELP),
  async list() {
    const { waiting } = await ask("GET", "/v1/moderation");
    if (!waiting.length) console.log("Nothing waits.");
    for (const { card, reports, strikes } of waiting) {
      console.log(`${card.id}  ${card.status}  “${plain(card.title)}” by ${plain(card.creator)}: ${counts(reports)}${strikes ? `, ${strikes} taken down before` : ""}`);
    }
  },
  async show(id) {
    const { card, package: made, reports, strikes, history } = await ask("GET", `/v1/moderation/${encodeURIComponent(id)}`);
    seen.set(id, card.revision);
    console.log(`“${plain(card.title)}” by ${plain(card.creator)}, ${card.status}, version ${card.revision}`);
    console.log(`Text: ${plain(card.about) || "none"}`);
    console.log(`Reports: ${counts(reports)}. Taken down before: ${strikes}`);
    for (const { at, action, detail } of history) console.log(`  ${new Date(at).toISOString().slice(0, 16)} ${action} ${plain(detail)}`);
    for (const effect of made.chain.effects) console.log(`  ${plain(JSON.stringify(effect))}`);
  },
  ...Object.fromEntries(
    ["restore", "remove", "ban"].map((action) => [
      action,
      async (id, reason) => {
        if (!seen.has(id)) throw new Error(`Look at it first: show ${plain(id ?? "p123")}`);
        await ask("POST", `/v1/moderation/${encodeURIComponent(id)}`, { action, reason, revision: seen.get(id) });
        seen.delete(id);
        console.log("Done.");
      },
    ]),
  ),
};

const handle = await signIn();
console.log(`Signed in as ${plain(handle ?? "someone without a name")}. "help" lists what there is.`);
const lines = createInterface({ input: process.stdin, output: process.stdout, prompt: "> " });
try {
  lines.prompt();
  for await (const line of lines) {
    const [name, ...rest] = line.trim().split(/\s+/);
    if (name === "quit") break;
    if (name) {
      try {
        if (!Object.hasOwn(commands, name)) throw new Error('"help" lists what there is.');
        await commands[name](...rest);
      } catch (error) {
        console.log(error.message);
      }
    }
    lines.prompt();
  }
} finally {
  lines.close();
  const { end } = await ask("DELETE", "/v1/session").catch(() => ({}));
  if (end) browse(new URL(`/v1/auth/end?${new URLSearchParams({ session: end })}`, service));
}
