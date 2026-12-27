// What requests and answers look like.

/** Something the app shows to the person as it is. */
export class No extends Error {
  readonly status: number;
  constructor(status: number, says: string) {
    super(says);
    this.status = status;
  }
}

/** The service can't right now, and says after how many seconds to ask again. */
export class Resting extends No {
  readonly seconds: number;
  constructor(seconds: number, says = "The community doesn't answer right now.") {
    super(503, says);
    this.seconds = seconds;
  }
}

export const GONE = "It isn't there any more.";

/** The largest package, and a little for what is around it. */
const MOST_BYTES = 64 * 1024 + 1024;

const HEADERS = {
  "Content-Type": "application/json; charset=utf-8",
  "Referrer-Policy": "no-referrer",
  "Strict-Transport-Security": "max-age=31536000",
  "X-Content-Type-Options": "nosniff",
};

export interface Answer {
  body: unknown;
  /** Presets it shows. Set only for what anyone may see, and so a cache too. */
  shows?: number[];
}

export function respond(status: number, body: unknown, headers: Record<string, string> = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { ...HEADERS, "Cache-Control": "no-store", ...headers },
  });
}

/** Reads no more than it has to of a body that is too large. */
export async function text(request: Request): Promise<string> {
  const large = new No(413, "That is too large.");
  if (Number(request.headers.get("Content-Length") ?? 0) > MOST_BYTES) throw large;
  if (!request.body) return "";
  const parts: Uint8Array[] = [];
  let size = 0;
  for await (const part of request.body) {
    size += part.byteLength;
    if (size > MOST_BYTES) throw large;
    parts.push(part);
  }
  return new TextDecoder().decode(await new Blob(parts).arrayBuffer());
}

/** The body's fields, or none if it isn't an object. */
export async function fields(request: Request): Promise<Record<string, unknown>> {
  try {
    const value: unknown = JSON.parse(await text(request));
    return typeof value === "object" && value !== null ? { ...value } : {};
  } catch (error) {
    if (error instanceof No) throw error;
    return {};
  }
}

/** The number in an ID such as p123. */
export function number(id: string): number {
  if (!/^p[1-9]\d{0,14}$/.test(id)) throw new No(404, GONE);
  return Number(id.slice(1));
}
