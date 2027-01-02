// Who a PC is, without keeping a list. An ID is random and signed, and the key
// that goes with it is made from it, so both can be checked with KEY alone.
// An ID nobody was given starts no Durable Object.

const text = new TextEncoder();
const RANDOM = 16;
const SIGNED = 12;
/** What base64url makes of an ID and of a key. */
const ID = /^[\w-]{38}$/;

export const encode = (bytes: Uint8Array) => bytes.toBase64({ alphabet: "base64url", omitPadding: true });

async function sign(secret: string, what: string, bytes: Uint8Array): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey("raw", text.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const head = text.encode(what);
  const all = new Uint8Array(head.length + bytes.length);
  all.set(head);
  all.set(bytes, head.length);
  return new Uint8Array(await crypto.subtle.sign("HMAC", key, all));
}

function same(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && crypto.subtle.timingSafeEqual(a, b);
}

async function keyOf(secret: string, id: string): Promise<string> {
  return encode(await sign(secret, "key:", text.encode(id)));
}

export async function newPc(secret: string): Promise<{ pc: string; key: string }> {
  const random = crypto.getRandomValues(new Uint8Array(RANDOM));
  const signed = (await sign(secret, "pc:", random)).subarray(0, SIGNED);
  const pc = encode(new Uint8Array([...random, ...signed]));
  return { pc, key: await keyOf(secret, pc) };
}

/** The ID in front of "ID.something", if it is one of ours. */
export async function pcOf(secret: string, token: string | null | undefined): Promise<string | null> {
  const [pc, rest] = (token ?? "").split(".", 2);
  if (!pc || !rest || !ID.test(pc)) return null;
  const bytes = Uint8Array.fromBase64(pc, { alphabet: "base64url" });
  const signed = (await sign(secret, "pc:", bytes.subarray(0, RANDOM))).subarray(0, SIGNED);
  return same(signed, bytes.subarray(RANDOM)) ? pc : null;
}

/** The ID of a PC that shows its key as "ID.key". */
export async function provenPc(secret: string, token: string | null): Promise<string | null> {
  const pc = await pcOf(secret, token);
  if (!pc) return null;
  return same(text.encode(token!.slice(pc.length + 1)), text.encode(await keyOf(secret, pc))) ? pc : null;
}
