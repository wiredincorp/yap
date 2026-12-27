// What people do with presets: open, keep, share, change, report, take down.
import { type Database, type Sql, audit, isDouble, randomId, raw, sha256, sql } from "./database.ts";
import { type Answer, GONE, No, fields, number, text } from "./http.ts";
import { COLUMNS, type Row, cards } from "./list.ts";
import { type Examined, examine, words } from "./rules.ts";
import type { Person } from "./sign_in.ts";

const MOST_OWN = 50;
/** This many people reporting a preset hide it until someone looks. */
const HIDE_AT = 3;
/** Why something is reported or taken down, as its creator reads it. */
const REASONS = {
  stolen: "it looks like someone else's work",
  offensive: "its name or text is offensive",
  loud: "it's painfully loud or broken",
  spam: "it's spam or an ad",
  other: "it breaks the rules",
};
const isReason = (reason: unknown): reason is keyof typeof REASONS =>
  typeof reason === "string" && Object.hasOwn(REASONS, reason);
/** Says what was decided, why, and who to ask when that is wrong. */
const takenDown = (reason: string, contact: string) =>
  `Taken down because ${REASONS[reason as keyof typeof REASONS]}.${contact && ` Not right? Write to ${contact}.`}`;
const HIDDEN = "Hidden automatically: several people reported it. Someone will look at it.";
/** The reports nobody has dealt with yet, counted by reason. */
const REPORTS = raw(`(SELECT json_group_object(reason, count) FROM
  (SELECT reason, count(*) AS count FROM reports WHERE preset_id = p.id AND heard_at IS NULL GROUP BY reason)) AS reports`);
const LOOK_FIRST = "Someone will look at the text first.";

export interface Named extends Person {
  handle: string;
}

/** What a request may touch, and when it came. */
export interface Task {
  db: Database;
  now: number;
  /** Where people write when they don't agree. */
  contact: string;
  /** Takes these presets out of the cache. */
  forget(ids: number[]): void;
}

type Found = Row & { owner_id: number; odd: number; fingerprint: string };

async function visible(db: Database, id: string, me?: Person): Promise<Found> {
  const row = await db.first<Found>(
    sql`SELECT ${COLUMNS}, p.owner_id, p.odd, p.fingerprint FROM presets AS p WHERE p.id = ${number(id)}`,
  );
  if (!row || (row.status !== "live" && row.owner_id !== me?.id)) throw new No(404, GONE);
  return row;
}

async function owned(db: Database, id: string, me: Named): Promise<Found> {
  const row = await visible(db, id, me);
  if (row.owner_id !== me.id) throw new No(403, "It isn't yours.");
  return row;
}

async function card(db: Database, id: number) {
  const row = await db.first<Row>(sql`SELECT ${COLUMNS} FROM presets AS p WHERE p.id = ${id}`);
  if (!row) throw new No(404, GONE);
  return (await cards(db, [row]))[0];
}

export async function open(db: Database, id: string, me?: Person): Promise<Answer> {
  const row = await visible(db, id, me);
  const [[shown], kept] = await Promise.all([
    cards(db, [row]),
    db.first<{ package: string }>(sql`SELECT package FROM packages WHERE preset_id = ${row.id}`),
  ]);
  return {
    body: { card: shown, package: JSON.parse(kept!.package) as unknown },
    ...(row.status === "live" && { shows: [row.id] }),
  };
}

/** What hangs on a preset, put in anew. Does nothing if the preset isn't there. */
async function parts(db: Database, id: number, made: Examined, me: Named): Promise<Sql[]> {
  const known = made.plugins.length
    ? await db.all<{ class_id: string; name: string; vendor: string }>(
        sql`SELECT k.class_id, k.name, k.vendor FROM json_each(${JSON.stringify(made.plugins.map((p) => p.classId.toUpperCase()))})
          CROSS JOIN plugins AS k ON k.class_id = value`,
      )
    : [];
  const plugins = made.plugins.map((plugin) => {
    const id = plugin.classId.toUpperCase();
    // Also searched under the name the service knows it by.
    return { ...plugin, classId: id, known: known.find((k) => k.class_id === id) };
  });
  const names = plugins.map((p) => `${p.known?.name ?? p.name} ${p.known?.vendor ?? p.vendor}`);
  const all = [made.title, me.handle, made.about, ...made.tags, ...made.effects, ...names].join(" ");
  const there = sql`EXISTS (SELECT 1 FROM presets WHERE id = ${id} AND owner_id = ${me.id})`;
  return [
    sql`DELETE FROM preset_tags WHERE preset_id = ${id} AND ${there}`,
    sql`INSERT INTO preset_tags (tag, preset_id)
      SELECT value, ${id} FROM json_each(${JSON.stringify(made.tags)}) WHERE ${there}`,
    sql`DELETE FROM preset_plugins WHERE preset_id = ${id} AND ${there}`,
    sql`INSERT INTO preset_plugins (preset_id, position, class_id, name, vendor, version)
      SELECT ${id}, key, value ->> 'classId', value ->> 'name', value ->> 'vendor', value ->> 'version'
      FROM json_each(${JSON.stringify(plugins)}) WHERE ${there}`,
    sql`DELETE FROM preset_search WHERE rowid = ${id} AND ${there}`,
    sql`INSERT INTO preset_search (rowid, title, words)
      SELECT ${id}, ${words(made.title).join(" ")}, ${words(all).join(" ")} WHERE ${there}`,
  ];
}

/** Who has the same chain in the list already. */
async function double(db: Database, fingerprint: string, but: number): Promise<No | undefined> {
  const same = await db.first<{ title: string; creator: string }>(
    sql`SELECT title, creator FROM presets INDEXED BY live_once
      WHERE fingerprint = ${fingerprint} AND status = 'live' AND id <> ${but}`,
  );
  return same && new No(409, `“${same.title}” by ${same.creator} is the same chain.`);
}

/** Does it, or says whose chain is the same: the database lets in only one. */
async function once<T>(db: Database, fingerprint: string, id: number, act: () => Promise<T>): Promise<T> {
  try {
    return await act();
  } catch (error) {
    if (!isDouble(error, "presets.fingerprint")) throw error;
    throw (await double(db, fingerprint, id)) ?? new No(409, "Someone just shared the same chain.");
  }
}

export async function create({ db, now }: Task, request: Request, me: Named) {
  await db.limit(me.id, "write", now);
  const body = await text(request);
  const made = examine(body, me.handle);
  const key = request.headers.get("Idempotency-Key");
  if (key !== null && !/^[\w-]{1,64}$/.test(key)) throw new No(400, "That key can't be used.");
  const hash = await sha256(body);
  const before = async () => {
    if (key === null) return undefined;
    const kept = await db.first<{ body_hash: string; preset_id: number }>(
      sql`SELECT body_hash, preset_id FROM made WHERE account_id = ${me.id} AND key = ${key}`,
    );
    if (kept && kept.body_hash !== hash) throw new No(409, "That key was for another preset.");
    return kept && card(db, kept.preset_id);
  };
  const already = await before();
  if (already) return already;

  const id = randomId();
  const values = [
    id, me.id, me.handle, made.title, made.titleKey, made.about, made.license,
    JSON.stringify(made.tags), JSON.stringify(made.effects), JSON.stringify(made.tone),
    made.plugins.length, Number(made.odd), made.fingerprint, now, now,
  ];
  const row = values.reduce<Sql>((all, value, index) => sql`${all}${raw(index ? ", " : "")}${value}`, raw(""));
  try {
    const [added] = await db.batch([
      sql`INSERT INTO presets (id, owner_id, creator, title, title_key, about, license, tags, effects,
          tone, plugin_count, odd, fingerprint, created_at, updated_at)
        SELECT ${row} WHERE (SELECT count(*) FROM presets WHERE owner_id = ${me.id}) < ${MOST_OWN}`,
      sql`INSERT INTO packages (preset_id, package)
        SELECT id, ${made.package} FROM presets WHERE id = ${id}`,
      ...(await parts(db, id, made, me)),
      ...(key === null
        ? []
        : [
            sql`INSERT INTO made (account_id, key, body_hash, preset_id, at)
              SELECT ${me.id}, ${key}, ${hash}, id, ${now} FROM presets WHERE id = ${id}`,
          ]),
    ]);
    if (!added!.meta.changes) throw new No(409, `You can have up to ${MOST_OWN} presets.`);
  } catch (error) {
    // The same try came twice at once, and the other one was quicker.
    const other = isDouble(error, "made.") && (await before());
    if (other) return other;
    throw error;
  }
  return card(db, id);
}

export async function change({ db, now, forget }: Task, id: string, request: Request, me: Named) {
  await db.limit(me.id, "write", now);
  const row = await owned(db, id, me);
  const made = examine(await text(request), me.handle);
  // Decided by what it is then, not by what it was when it was looked up.
  const odd = sql`status = 'live' AND ${Number(made.odd)}`;
  await once(db, made.fingerprint, row.id, async () =>
    db.batch([
      sql`UPDATE presets SET title = ${made.title}, title_key = ${made.titleKey}, about = ${made.about},
          license = ${made.license}, tags = ${JSON.stringify(made.tags)},
          effects = ${JSON.stringify(made.effects)}, tone = ${JSON.stringify(made.tone)},
          plugin_count = ${made.plugins.length}, odd = ${Number(made.odd)},
          fingerprint = ${made.fingerprint}, updated_at = ${now}, revision = revision + 1,
          note = CASE WHEN ${odd} THEN ${LOOK_FIRST} ELSE note END,
          status = CASE WHEN ${odd} THEN 'held' ELSE status END
        WHERE id = ${row.id} AND owner_id = ${me.id}`,
      sql`UPDATE packages SET package = ${made.package} WHERE preset_id = ${row.id}`,
      ...(await parts(db, row.id, made, me)),
      audit(now, me.id, "change", row.id),
    ]),
  );
  forget([row.id]);
  return card(db, row.id);
}

export async function publish({ db, now }: Task, id: string, request: Request, me: Named) {
  const row = await owned(db, id, me);
  if ((await fields(request)).mine !== true) throw new No(422, "Say that it is yours to share first.");
  if (row.status === "held") throw new No(409, "It waits for someone to look at it.");
  if (row.status === "removed") throw new No(409, "It was taken down.");
  if (row.status === "draft") {
    const same = await double(db, row.fingerprint, row.id);
    if (same) throw same;
    await db.limit(me.id, "publish", now);
    await once(db, row.fingerprint, row.id, () =>
      db.batch([
        sql`UPDATE presets SET updated_at = ${now},
            note = CASE WHEN odd THEN ${LOOK_FIRST} ELSE '' END,
            status = CASE WHEN odd THEN 'held' ELSE 'live' END
          WHERE id = ${row.id} AND owner_id = ${me.id} AND status = 'draft'`,
        audit(now, me.id, "publish", row.id),
      ]),
    );
  }
  return card(db, row.id);
}

export async function unpublish({ db, now, forget }: Task, id: string, me: Named) {
  const row = await owned(db, id, me);
  // Hiding one must not get it past a look at it: only what is live is a draft
  // again.
  if (row.status === "live") {
    await db.batch([
      sql`UPDATE presets SET status = 'draft' WHERE id = ${row.id} AND owner_id = ${me.id} AND status = 'live'`,
      audit(now, me.id, "unpublish", row.id),
    ]);
    forget([row.id]);
  }
  return card(db, row.id);
}

export async function remove({ db, now, forget }: Task, id: string, me: Named) {
  const row = await owned(db, id, me);
  await db.batch([
    sql`DELETE FROM presets WHERE id = ${row.id} AND owner_id = ${me.id}`,
    audit(now, me.id, "delete", row.id),
  ]);
  forget([row.id]);
  return {};
}

export async function add({ db }: Task, id: string, me?: Person) {
  const row = await visible(db, id, me);
  // Guests don't count: nothing tells one from another.
  if (!me?.handle || me.id === row.owner_id || row.status !== "live") return { adds: row.adds };
  await db.run(sql`INSERT OR IGNORE INTO adds (preset_id, account_id) VALUES (${row.id}, ${me.id})`);
  return db.first<{ adds: number }>(sql`SELECT adds FROM presets WHERE id = ${row.id}`);
}

export async function report({ db, now, forget }: Task, id: string, request: Request, me: Named) {
  await db.limit(me.id, "report", now);
  const { reason } = await fields(request);
  if (!isReason(reason)) throw new No(422, "Pick a reason.");
  const row = await visible(db, id, me);
  if (row.owner_id === me.id) throw new No(409, "It's your own.");
  const results = await db.batch([
    sql`INSERT INTO reports (preset_id, account_id, reason, at) VALUES (${row.id}, ${me.id}, ${reason}, ${now})
      ON CONFLICT DO UPDATE SET reason = excluded.reason, at = excluded.at,
        -- What a moderator found to be fine stays so until it is changed.
        heard_at = CASE WHEN heard_at < ${row.updated_at} THEN NULL ELSE heard_at END`,
    sql`UPDATE presets SET status = 'held', note = ${HIDDEN}
      WHERE id = ${row.id} AND status = 'live'
        AND (SELECT count(*) FROM reports WHERE preset_id = ${row.id} AND heard_at IS NULL) >= ${HIDE_AT}`,
    audit(now, me.id, "report", row.id, reason),
  ]);
  if (results[1]!.meta.changes) forget([row.id]);
  return {};
}

/** What waits for a moderator, the oldest first. */
export async function waiting(db: Database) {
  const rows = await db.all<Row & { reports: string; strikes: number }>(
    sql`SELECT ${COLUMNS}, ${REPORTS}, a.strikes
      FROM (SELECT id, min(at) AS since FROM
          (SELECT * FROM (SELECT id, updated_at AS at FROM presets INDEXED BY presets_held
            WHERE status = 'held' ORDER BY updated_at LIMIT 100)
          UNION ALL SELECT * FROM (SELECT preset_id, at FROM reports INDEXED BY reports_open
            WHERE heard_at IS NULL ORDER BY at LIMIT 300))
        GROUP BY id ORDER BY since LIMIT 100) AS w
      CROSS JOIN presets AS p ON p.id = w.id
      CROSS JOIN accounts AS a ON a.id = p.owner_id
      ORDER BY w.since`,
  );
  const shown = await cards(db, rows);
  return {
    waiting: rows.map((row, index) => ({
      card: shown[index],
      reports: JSON.parse(row.reports) as Record<string, number>,
      strikes: row.strikes,
    })),
  };
}

/** One preset for a moderator, hidden or not, and what was done about it before. */
export async function look(db: Database, id: string) {
  const row = await db.first<Row & { reports: string; strikes: number; package: string }>(
    sql`SELECT ${COLUMNS}, ${REPORTS}, a.strikes, k.package FROM presets AS p
      CROSS JOIN accounts AS a ON a.id = p.owner_id
      CROSS JOIN packages AS k ON k.preset_id = p.id
      WHERE p.id = ${number(id)}`,
  );
  if (!row) throw new No(404, GONE);
  const [[card], history] = await Promise.all([
    cards(db, [row]),
    db.all<{ at: number; action: string; detail: string }>(
      sql`SELECT at, action, detail FROM audit WHERE preset_id = ${row.id} ORDER BY id DESC LIMIT 30`,
    ),
  ]);
  return {
    card,
    package: JSON.parse(row.package) as unknown,
    reports: JSON.parse(row.reports) as Record<string, number>,
    strikes: row.strikes,
    history,
  };
}

/**
 * {action, reason?, revision?}. The revision is the one that was looked at: if
 * its creator changed it since, nothing happens.
 */
export async function decide({ db, now, contact, forget }: Task, id: string, request: Request, me: Named) {
  const { action, reason, revision } = await fields(request);
  if (action !== "restore" && action !== "remove" && action !== "ban") throw new No(422, "restore, remove or ban");
  if (action !== "restore" && !isReason(reason)) throw new No(422, "Pick a reason.");
  const row = await db.first<{
    id: number;
    owner_id: number;
    fingerprint: string;
    revision: number;
    status: string;
    role: string;
  }>(
    sql`SELECT p.id, p.owner_id, p.fingerprint, p.revision, p.status, a.role FROM presets AS p
      JOIN accounts AS a ON a.id = p.owner_id WHERE p.id = ${number(id)}`,
  );
  if (!row) throw new No(404, GONE);
  if (row.owner_id === me.id) throw new No(403, "It's your own. Someone else has to decide.");
  const changed = new No(409, "It changed in the meantime. Look again.");
  if (revision !== undefined && revision !== row.revision) throw changed;

  if (action === "ban") {
    if (row.role === "moderator") throw new No(403, "A moderator can't be banned.");
    const theirs = await db.all<{ id: number }>(sql`SELECT id FROM presets WHERE owner_id = ${row.owner_id}`);
    const owner = sql`${row.owner_id}`;
    // The account stays, empty: it keeps the name taken and the person out.
    await db.batch([
      sql`UPDATE accounts SET banned_at = ${now} WHERE id = ${owner}`,
      sql`DELETE FROM sessions WHERE account_id = ${owner}`,
      sql`DELETE FROM codes WHERE account_id = ${owner}`,
      sql`DELETE FROM reports WHERE account_id = ${owner}`,
      sql`DELETE FROM adds WHERE account_id = ${owner}`,
      sql`DELETE FROM usage WHERE account_id = ${owner}`,
      sql`DELETE FROM presets WHERE owner_id = ${owner}`,
      audit(now, me.id, "ban", null, `${row.owner_id} ${reason}`),
    ]);
    forget(theirs.map((preset) => preset.id));
    return {};
  }

  // All of it only while the preset is still what was looked at.
  const as = sql`id = ${row.id} AND revision = ${row.revision} AND status = ${row.status}`;
  const still = sql`EXISTS (SELECT 1 FROM presets WHERE ${as})`;
  const [strike, to, note] =
    action === "remove"
      ? [Number(row.status !== "removed"), "removed", takenDown(reason as string, contact)]
      : // A draft was taken back by its creator, and only they share it again.
        [-Number(row.status === "removed"), row.status === "draft" ? "draft" : "live", ""];
  const results = await once(db, row.fingerprint, row.id, () =>
    db.batch([
      sql`UPDATE accounts SET strikes = max(0, strikes + ${strike}) WHERE id = ${row.owner_id} AND ${still}`,
      sql`UPDATE reports SET heard_at = ${now} WHERE preset_id = ${row.id} AND heard_at IS NULL AND ${still}`,
      sql`INSERT INTO audit (at, actor_id, action, preset_id, detail)
        SELECT ${now}, ${me.id}, ${action}, ${row.id}, ${action === "remove" ? reason : ""} WHERE ${still}`,
      sql`UPDATE presets SET status = ${to}, note = ${note} WHERE ${as}`,
    ]),
  );
  if (!results[3]!.meta.changes) throw changed;
  forget([row.id]);
  return {};
}

export async function own(db: Database, me: Named) {
  const rows = await db.all<Row>(
    sql`SELECT ${COLUMNS} FROM presets AS p WHERE p.owner_id = ${me.id} ORDER BY p.updated_at DESC, p.id DESC`,
  );
  return { presets: await cards(db, rows), total: rows.length, more: false, next: null };
}
