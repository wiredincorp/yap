// The service behind yap's community presets: a small HTTP API over one D1
// database. docs/COMMUNITY-PRESETS.md has the contract; community/ has the
// same in memory, and community/tests/contract.rs asks both the same.
import { Database, audit, sql } from "./database.ts";
import { type Answer, No, Resting, respond } from "./http.ts";
import { list } from "./list.ts";
import * as presets from "./presets.ts";
import * as people from "./sign_in.ts";

const DAY = 86_400_000;

/** Guests by address, IPv6 by the network a home has. It is not kept. */
function address(request: Request): string {
  const address = request.headers.get("CF-Connecting-IP") ?? "local";
  return address.includes(":") ? address.split(":").slice(0, 4).join(":") : address;
}

async function allow(limiter: RateLimit, key: string) {
  if (!(await limiter.limit({ key })).success) {
    throw new No(429, "That was a lot at once. Try again later.");
  }
}

async function answer(request: Request, env: Env, db: Database, task: presets.Task): Promise<Answer | Response> {
  const url = new URL(request.url);
  const { method } = request;
  const path = url.pathname.split("/").slice(1);
  if (path.shift() !== "v1") throw new No(404, "There is nothing there.");
  const [what, id] = path;
  const route = `${method} ${path.map((part, at) => (at === 1 && what !== "auth" && what !== "me" ? "*" : part)).join("/")}`;

  if (route === "GET health") {
    return { body: { ok: true, signIn: people.canSignIn(env), readOnly: Boolean(env.READ_ONLY) } };
  }
  // Also while changes are paused: who is signed out at WorkOS has to be here.
  if (route === "POST auth/events") {
    task.forget(await people.hear(db, env, request, task.now));
    return { body: {} };
  }
  await allow(env.GUESTS, address(request));
  if (route === "DELETE session") return { body: await people.signOut(db, request) };
  if (route === "GET auth/end") return people.end(env, request);
  if (route === "GET auth/ended") return people.ended();
  if (env.READ_ONLY && (method !== "GET" || what === "auth")) {
    throw new No(503, "Changes are paused for now. Try again later.");
  }
  switch (route) {
    // The same for everyone, whoever asks.
    case "GET presets":
      return list(db, url.searchParams);
    case "GET auth/start":
      await allow(env.SIGN_INS, address(request));
      return people.start(db, env, request, task.now);
    case "GET auth/callback":
      await allow(env.SIGN_INS, address(request));
      return people.finish(db, env, request, task.now);
    case "POST session":
      await allow(env.SIGN_INS, address(request));
      return { body: await people.session(db, request, task.now) };
  }

  const me = await people.person(db, request, task.now);
  if (route === "GET presets/*") {
    const opened = await presets.open(db, id!, me);
    return me ? { body: opened.body } : opened;
  }
  if (me) await allow(env.WRITES, String(me.id));
  if (route === "POST presets/*/adds") return { body: await presets.add(task, id!, me) };
  if (!me) throw new No(401, "Sign in first.");
  switch (route) {
    case "GET me":
      return { body: { handle: me.handle } };
    case "PUT me":
      return { body: await people.name(db, request, me, task.now) };
    case "DELETE me":
      task.forget(await people.leave(db, env, me, task.now));
      return { body: {} };
  }

  if (!me.handle) throw new No(403, "Pick a name first.");
  const named = me as presets.Named;
  if (what === "moderation") {
    if (me.role !== "moderator") throw new No(404, "There is nothing there.");
    if (route === "GET moderation") return { body: await presets.waiting(db) };
    if (route === "GET moderation/*") return { body: await presets.look(db, id!) };
    if (route === "POST moderation/*") return { body: await presets.decide(task, id!, request, named) };
  }
  switch (route) {
    case "GET me/presets":
      return { body: await presets.own(db, named) };
    case "POST presets":
      return { body: await presets.create(task, request, named) };
    case "PUT presets/*":
      return { body: await presets.change(task, id!, request, named) };
    case "DELETE presets/*":
      return { body: await presets.remove(task, id!, named) };
    case "POST presets/*/publish":
      return { body: await presets.publish(task, id!, request, named) };
    case "POST presets/*/unpublish":
      return { body: await presets.unpublish(task, id!, named) };
    case "POST presets/*/reports":
      return { body: await presets.report(task, id!, request, named) };
  }
  throw new No(404, "There is nothing there.");
}

const tag = (id: number) => `p${id}`;

export default {
  async fetch(request, env, context) {
    // With the test sign-in anyone can be anyone, so only this PC gets that.
    if (env.PLACE === "local" && !["127.0.0.1", "localhost"].includes(new URL(request.url).hostname)) {
      return respond(421, { error: "This is only for this PC." });
    }
    const db = new Database(env.DB);
    const task: presets.Task = {
      db,
      now: Date.now(),
      contact: env.CONTACT,
      forget(ids) {
        // Should it fail, the cache forgets by itself soon after.
        const cache = (context as { cache?: { purge(what: { tags: string[] }): Promise<unknown> } }).cache;
        if (ids.length && cache) context.waitUntil(cache.purge({ tags: ids.map(tag) }).catch(() => {}));
      },
    };
    let response: Response;
    try {
      const found = await answer(request, env, db, task);
      if (found instanceof Response) {
        response = found;
      } else {
        const seconds = Number(env.CACHE_SECONDS) || 0;
        const keep = found.shows && seconds > 0;
        response = respond(200, found.body, {
          ...(keep && {
            // Rather yesterday's list than none, should the database be out.
            "Cache-Control": `public, max-age=${seconds}, stale-if-error=86400`,
            "Cache-Tag": found.shows!.map(tag).join(","),
          }),
        });
      }
    } catch (error) {
      if (error instanceof No) {
        response = respond(error.status, { error: error.message });
        const wait = error instanceof Resting ? error.seconds : error.status === 429 ? 60 : 0;
        if (wait) response.headers.set("Retry-After", String(wait));
      } else {
        console.error({ what: "failed", error: String(error) });
        response = respond(500, { error: "Something went wrong there. Try again later." });
      }
    }
    // What it cost, and nothing about who asked for what.
    const cost = { status: response.status, read: db.read, written: db.written };
    console.log({ what: request.method, ...cost });
    if (env.PLACE === "local") response.headers.set("X-Rows", `${db.read},${db.written}`);
    return response;
  },

  async scheduled(_event, env) {
    const now = Date.now();
    const db = new Database(env.DB);
    await db.batch([
      sql`DELETE FROM logins WHERE expires_at <= ${now}`,
      sql`DELETE FROM codes WHERE expires_at <= ${now}`,
      sql`DELETE FROM sessions WHERE expires_at <= ${now}`,
      sql`DELETE FROM made WHERE at <= ${now - 7 * DAY}`,
      sql`DELETE FROM audit WHERE at <= ${now - 180 * DAY}`,
      sql`DELETE FROM reports INDEXED BY reports_heard WHERE heard_at <= ${now - 180 * DAY}`,
      audit(now, null, "tidy"),
    ]);
    await people.tidy(db, env, now);
  },
} satisfies ExportedHandler<Env>;
