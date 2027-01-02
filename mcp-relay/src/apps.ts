/** Which web app a sign-in goes back to. Nothing else can be connected, so a
 * link someone made up can't send a code to them. yap-mcp checks the same
 * again; engine/mcp/tests/web_apps.json is tried on both. */
export function appOf(redirect: string): string | null {
  const url = URL.parse(redirect);
  // Written any other way than it comes out, it is not taken.
  if (!url || url.href !== redirect || url.protocol !== "https:") return null;
  if (url.port || url.username || url.password || url.search || url.hash) return null;
  switch (url.hostname) {
    case "chatgpt.com":
      return url.pathname === "/connector_platform_oauth_redirect" || /^\/connector\/oauth\/[^/]+$/.test(url.pathname) ? "ChatGPT" : null;
    case "claude.ai":
    case "claude.com":
      return url.pathname === "/api/mcp/auth_callback" ? "Claude" : null;
    case "agent.meta.ai":
    case "muse.ai":
      return url.pathname === "/api/hatch/oauth/callback" ? "Muse" : null;
    default:
      return null;
  }
}

/** For the pages' form-action: a form's answer may lead on to these. */
export const HOSTS = ["chatgpt.com", "claude.ai", "claude.com", "agent.meta.ai", "muse.ai"];

/** The client's ID holds where it may be sent back to; nothing is kept. */
export function clientId(redirects: string[]): string {
  return new TextEncoder().encode(JSON.stringify(redirects)).toBase64({ alphabet: "base64url", omitPadding: true });
}

export function appOfClient(client: string, redirect: string): string | null {
  try {
    const known: unknown = JSON.parse(new TextDecoder().decode(Uint8Array.fromBase64(client, { alphabet: "base64url" })));
    return Array.isArray(known) && known.includes(redirect) ? appOf(redirect) : null;
  } catch {
    return null;
  }
}
