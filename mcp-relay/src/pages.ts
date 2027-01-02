import { HOSTS } from "./apps.ts";

const SAFE = {
  "cache-control": "no-store",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
  "content-security-policy":
    `default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' ${HOSTS.map((h) => `https://${h}`).join(" ")}`,
};

export function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { ...SAFE, "content-type": "application/json", ...headers } });
}

export function redirect(to: URL): Response {
  return new Response(null, { status: 303, headers: { ...SAFE, location: to.href } });
}

const escaped = (text: string) => text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** Everything in a page is ours. What others sent is only in `hidden`, and
 * nothing a PC says is ever shown but a number of two digits: anyone can
 * connect a PC, and this is yap's address. */
export function page(
  status: number,
  title: string,
  text: string,
  more: { number?: string; form?: Record<string, string>; next?: string } = {},
): Response {
  const number = more.number ? `<strong>${escaped(more.number)}</strong>` : "";
  const hidden = Object.entries(more.form ?? {})
    .map(([name, value]) => `<input type=hidden name="${escaped(name)}" value="${escaped(value)}">`)
    .join("");
  const form = more.form
    ? `<form method=post action=/authorize>${hidden}<input name=code aria-label="Code from yap" placeholder="XXXX-XXXX" required autofocus autocomplete=off autocapitalize=characters spellcheck=false maxlength=12><button>Continue</button></form>`
    : "";
  const html = `<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content="width=device-width"><title>yap</title><style>
body{background:#181b1e;color:#f4f6f8;font:16px/1.5 'Segoe UI',system-ui,sans-serif;display:grid;place-content:center;text-align:center;min-height:90vh;margin:0;padding:16px}
h1{font-size:22px;margin:0}p{color:#b4bcc7;max-width:26em;margin:12px auto}strong{font-size:64px;color:#b2ff1a}
form{display:flex;flex-wrap:wrap;gap:8px;justify-content:center;margin-top:12px}
input,button{font:inherit;border:0;border-radius:10px;padding:10px 14px}
input{background:#262b30;color:inherit;width:9em;text-align:center;letter-spacing:.1em;text-transform:uppercase}
button{background:#b2ff1a;color:#181b1e;font-weight:600;cursor:pointer}:focus-visible{outline:2px solid #b2ff1a;outline-offset:2px}
</style><h1>${escaped(title)}</h1>${number}<p>${escaped(text)}</p>${form}</html>`;
  const headers: Record<string, string> = { ...SAFE, "content-type": "text/html; charset=utf-8" };
  if (more.next) headers.refresh = `2; url=${more.next}`;
  return new Response(html, { status, headers });
}
