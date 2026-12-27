// D1, counting what each request costs, and what is limited per person.
import { No, Resting } from "./http.ts";

const HOUR = 3_600_000;
/** What a person may do how often: the most, and in how many milliseconds. */
const LIMITS = {
  write: [60, HOUR],
  publish: [10, 24 * HOUR],
  report: [20, 24 * HOUR],
} as const;

/** How long to leave D1 alone once it is used up for the day. */
const REST = 10 * 60_000;
/** Until when this Worker doesn't ask it. */
let restUntil = 0;

/**
 * What D1 says when it can't, as something to tell the app; other errors stay
 * what they are. The texts are from
 * https://developers.cloudflare.com/d1/observability/debug-d1/
 */
function because(error: unknown): unknown {
  const text = String(error);
  const spent = /free tier daily row (read|write) limit/.exec(text);
  if (spent) {
    // Asking on would only fail; writing being over still leaves reading.
    if (spent[1] === "read") restUntil = Date.now() + REST;
    const midnight = 86_400 - ((Date.now() / 1000) % 86_400);
    console.error({ what: "daily limit", of: spent[1] });
    return new Resting(Math.ceil(Math.min(midnight, 3600)), "The community had a busy day and rests for now.");
  }
  if (/overloaded|was reset|to be reset|connection lost|disconnected|timeout|storage limit|DB size/i.test(text)) {
    console.error({ what: "D1 can't", error: text });
    return new Resting(60);
  }
  return error;
}

async function asking<T>(answer: () => Promise<T>): Promise<T> {
  if (Date.now() < restUntil) {
    throw new Resting(REST / 1000, "The community had a busy day and rests for now.");
  }
  try {
    return await answer();
  } catch (error) {
    throw because(error);
  }
}

/** A piece of SQL with its values apart from it. */
export class Sql {
  readonly text: string;
  readonly values: unknown[];
  constructor(text: string, values: unknown[]) {
    this.text = text;
    this.values = values;
  }
}

/** Binds what is put into it, except for other pieces, which become part of it. */
export function sql(texts: TemplateStringsArray, ...parts: unknown[]): Sql {
  let text = texts[0]!;
  const values: unknown[] = [];
  parts.forEach((part, index) => {
    if (part instanceof Sql) {
      text += part.text;
      values.push(...part.values);
    } else {
      text += "?";
      values.push(part);
    }
    text += texts[index + 1];
  });
  return new Sql(text, values);
}

/** Text of ours, never of a request's. */
export const raw = (text: string) => new Sql(text, []);

export class Database {
  read = 0;
  written = 0;
  readonly #d1: D1Database;

  constructor(d1: D1Database) {
    this.#d1 = d1;
  }

  prepare({ text, values }: Sql) {
    return this.#d1.prepare(text).bind(...values);
  }

  /** All of them happen, or none. */
  async batch(statements: Sql[]) {
    const results = await asking(() => this.#d1.batch(statements.map((statement) => this.prepare(statement))));
    for (const { meta } of results) this.#count(meta);
    return results;
  }

  async all<T>(statement: Sql): Promise<T[]> {
    const { results, meta } = await asking(() => this.prepare(statement).all<T>());
    this.#count(meta);
    return results;
  }

  async first<T>(statement: Sql): Promise<T | undefined> {
    return (await this.all<T>(statement))[0];
  }

  /** How many rows it changed. */
  async run(statement: Sql): Promise<number> {
    const { meta } = await asking(() => this.prepare(statement).run());
    this.#count(meta);
    return meta.changes;
  }

  #count(meta: D1Meta) {
    this.read += meta.rows_read;
    this.written += meta.rows_written;
  }

  /** Counts exactly and everywhere, unlike the rate limits in wrangler.jsonc. */
  async limit(account: number, what: keyof typeof LIMITS, now: number) {
    const [most, time] = LIMITS[what];
    const over = now - time;
    const counted = await this.first(
      sql`INSERT INTO usage (account_id, what, since, count) VALUES (${account}, ${what}, ${now}, 1)
        ON CONFLICT DO UPDATE SET
          count = CASE WHEN since <= ${over} THEN 1 ELSE count + 1 END,
          since = CASE WHEN since <= ${over} THEN ${now} ELSE since END
        WHERE count < ${most} OR since <= ${over}
        RETURNING count`,
    );
    if (!counted) throw new No(429, "That was a lot at once. Try again later.");
  }
}

/** Remembers who did what, in numbers only. */
export const audit = (at: number, actor: number | null, action: string, preset: number | null = null, detail = "") =>
  sql`INSERT INTO audit (at, actor_id, action, preset_id, detail)
    VALUES (${at}, ${actor}, ${action}, ${preset}, ${detail})`;

/** Whether a statement failed because something like it is there already. */
export const isDouble = (error: unknown, what: string) =>
  error instanceof Error && error.message.includes(`UNIQUE constraint failed: ${what}`);

/** 48 random bits, which a JSON number holds exactly. */
export function randomId(): number {
  const parts = crypto.getRandomValues(new Uint16Array(3));
  return parts.reduce((id, part) => id * 65536 + part, 0) || 1;
}

export function base64url(bytes: ArrayBuffer | Uint8Array): string {
  return new Uint8Array(bytes).toBase64({ alphabet: "base64url", omitPadding: true });
}

export const randomToken = () => base64url(crypto.getRandomValues(new Uint8Array(32)));

export const sha256 = async (text: string) =>
  base64url(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
