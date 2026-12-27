// Browsing: lists anyone may see. However many presets there are, one request
// reads no more than a fixed number of rows.
import { base64url, type Database, raw, type Sql, sql } from "./database.ts";
import { type Answer, No } from "./http.ts";
import { checkTag, words } from "./rules.ts";

const MOST_PAGE = 60;
/** How many presets one page looks at, for filters that few of them pass. */
const LOOK_AT = 500;
/** How many are counted, and how many of a kind a search looks at. */
const COUNTED = 300;

/** What each order goes by, the index that has it, and which way it goes. */
const SORTS = {
  popular: { key: "adds", index: "live_popular", way: "DESC", after: "<" },
  new: { key: "updated_at", index: "live_new", way: "DESC", after: "<" },
  name: { key: "title_key", index: "live_name", way: "ASC", after: ">" },
} as const;

export interface Row {
  id: number;
  creator: string;
  title: string;
  title_key: string;
  about: string;
  license: string;
  tags: string;
  effects: string;
  tone: string;
  plugin_count: number;
  status: string;
  note: string;
  adds: number;
  revision: number;
  updated_at: number;
}

/** What a Row is made of, of presets called p. */
export const COLUMNS = raw(
  `p.id, p.creator, p.title, p.title_key, p.about, p.license, p.tags, p.effects, p.tone,
  p.plugin_count, p.status, p.note, p.adds, p.revision, p.updated_at`,
);

interface Need {
  preset_id: number;
  class_id: string;
  name: string;
  vendor: string;
  version: string;
  verified: number;
}

/** Rows as the app reads them, with the plugins they need. */
export async function cards(db: Database, rows: Row[]) {
  const asking = rows.filter((row) => row.plugin_count > 0).map((row) => row.id);
  const needs = asking.length
    ? await db.all<Need>(
        sql`SELECT n.preset_id, n.class_id, coalesce(k.name, n.name) AS name,
           coalesce(k.vendor, n.vendor) AS vendor, n.version, k.class_id IS NOT NULL AS verified
         FROM json_each(${JSON.stringify(asking)}) AS wanted
         CROSS JOIN preset_plugins AS n ON n.preset_id = wanted.value
         LEFT JOIN plugins AS k ON k.class_id = n.class_id
         ORDER BY n.preset_id, n.position`,
      )
    : [];
  const by = Map.groupBy(needs, (need) => need.preset_id);
  return rows.map((row) => ({
    id: `p${row.id}`,
    title: row.title,
    about: row.about,
    tags: JSON.parse(row.tags) as string[],
    creator: row.creator,
    license: row.license,
    effects: JSON.parse(row.effects) as string[],
    needs: (by.get(row.id) ?? []).map((need) => ({
      classId: need.class_id,
      name: need.name,
      vendor: need.vendor,
      version: need.version,
      verified: need.verified === 1,
    })),
    tone: JSON.parse(row.tone) as number[],
    adds: row.adds,
    updated: row.updated_at,
    revision: row.revision,
    status: row.status,
    ...(row.note && { note: row.note }),
  }));
}

/** How many of those it looked at are in the list. */
interface Counted {
  total: number;
  looked: number;
}

type Place = [key: number | string, id: number];

const cursor = (sort: string, [key, id]: Place) =>
  base64url(new TextEncoder().encode(JSON.stringify([sort, key, id])));

function place(sort: string, text: string): Place {
  try {
    const bytes = Uint8Array.fromBase64(text, { alphabet: "base64url" });
    const [of, key, id] = JSON.parse(new TextDecoder().decode(bytes));
    const right = sort === "name" ? typeof key === "string" : Number.isSafeInteger(key);
    if (of === sort && right && Number.isSafeInteger(id)) return [key, id];
  } catch {}
  throw new No(400, "That page is not there.");
}

export async function list(db: Database, query: URLSearchParams): Promise<Answer> {
  const asked = (key: string) => query.get(key) || undefined;
  const q = asked("q") ?? "";
  if (new TextEncoder().encode(q).length > 200) throw new No(400, "That is too long to look for.");
  const wanted = q ? words(q) : [];
  const tag = asked("tag");
  if (tag) checkTag(tag);
  const plugins = asked("plugins");
  if (plugins && plugins !== "none" && plugins !== "some") throw new No(400, "plugins is none or some");
  const creator = asked("creator");
  const sort = asked("sort") ?? "popular";
  if (!Object.hasOwn(SORTS, sort)) throw new No(400, "There is no such order.");
  const by = SORTS[sort as keyof typeof SORTS];
  const size = asked("limit") ?? "30";
  if (!/^\d{1,6}$/.test(size)) throw new No(400, "limit is a number");
  const limit = Math.min(Math.max(Number(size), 1), MOST_PAGE);
  const after = asked("cursor");
  const from = after ? place(sort, after) : undefined;

  const live = sql`p.status = 'live'`;
  const passes = sql`${tag ? sql`EXISTS (SELECT 1 FROM preset_tags AS t WHERE t.tag = ${tag} AND t.preset_id = p.id)` : raw("TRUE")}
    AND ${plugins ? raw(`p.plugin_count ${plugins === "none" ? "=" : ">"} 0`) : raw("TRUE")}`;
  const beyond = from ? sql`(p.${raw(by.key)}, p.id) ${raw(by.after)} (${from[0]}, ${from[1]})` : raw("TRUE");
  const order = raw(`ORDER BY p.${by.key} ${by.way}, p.id ${by.way}`);

  // Few enough to put in order: what a search finds, or what one person made.
  let few: Sql | undefined;
  if (wanted.length) {
    const words = wanted.map((word) => `"${word}"*`).join(" ");
    const some = (match: string) => sql`SELECT * FROM (SELECT rowid AS found FROM preset_search
      WHERE preset_search MATCH ${match} ORDER BY rowid LIMIT ${COUNTED})`;
    // Common words are in more than it looks at, so names go first.
    few = sql`(${some(`title : (${words})`)} UNION ${some(`words : (${words})`)})
      CROSS JOIN presets AS p ON p.id = found
      WHERE ${live} AND ${creator ? sql`p.creator = ${creator}` : raw("TRUE")}`;
  } else if (creator) {
    few = sql`presets AS p INDEXED BY live_creator WHERE ${live} AND p.creator = ${creator}`;
  }

  let rows: (Row & Partial<Counted>)[];
  let last: Place | undefined;
  if (few) {
    // All of them have to be read to be put in order, so they count on the way.
    rows = await db.all<Row & Counted>(
      sql`SELECT * FROM (SELECT ${COLUMNS}, ${passes} AS passes, sum(${passes}) OVER () AS total,
          count(*) OVER () AS looked FROM ${few}) AS p
        WHERE passes AND ${beyond} ${order} LIMIT ${limit + 1}`,
    );
  } else {
    // Walks along the order and stops when the page is full, or has looked long
    // enough: then the page is short, and "next" goes on from there.
    const walk = sql`SELECT p.id, p.${raw(by.key)} AS key FROM presets AS p INDEXED BY ${raw(by.index)}
      WHERE ${live} AND ${beyond} ${order}`;
    rows = await db.all<Row>(
      sql`SELECT ${COLUMNS} FROM (${walk} LIMIT ${LOOK_AT}) AS w CROSS JOIN presets AS p ON p.id = w.id
        WHERE ${passes} LIMIT ${limit + 1}`,
    );
    if (rows.length <= limit && (tag || plugins)) {
      const end = await db.first<{ key: number | string; id: number }>(
        sql`${walk} LIMIT 1 OFFSET ${LOOK_AT - 1}`,
      );
      if (end) last = [end.key, end.id];
    }
  }
  if (rows.length > limit) {
    rows.length = limit;
    const row = rows[limit - 1]!;
    last = [row[by.key], row.id];
  }

  let counted: Counted | undefined;
  if (!from && rows[0]?.looked !== undefined) {
    counted = rows[0] as Counted;
  } else if (!from && last) {
    let all = sql`presets AS p INDEXED BY live_popular WHERE ${live}`;
    if (tag) all = sql`preset_tags AS a CROSS JOIN presets AS p ON p.id = a.preset_id WHERE a.tag = ${tag}`;
    counted = await db.first<Counted>(
      sql`SELECT coalesce(sum(passes), 0) AS total, count(*) AS looked
        FROM (SELECT ${live} AND ${passes} AS passes FROM ${all} LIMIT ${COUNTED + 1})`,
    );
  }
  const total = from ? 0 : Math.min(counted?.total ?? rows.length, COUNTED);
  // There may be more than it looked at. One person's are all looked at.
  const more = !!counted && counted.looked >= COUNTED && (wanted.length > 0 || !creator);
  return {
    body: { presets: await cards(db, rows), total, more, next: last ? cursor(sort, last) : null },
    shows: rows.map((row) => row.id),
  };
}
