import { join } from "node:path";
import { here } from "./wrangler.mjs";

// On Windows, local workerd can lose HTTPS connections to WorkOS even
// when Node reaches it. Keep the Worker's normal auth and token checks.
// Only the three server-side requests for this staging client go via Node.
export function stagingFetch(client, send = fetch) {
  if (!/^client_[0-9A-Za-z]{10,64}$/.test(client)) throw new Error("Invalid staging client ID");
  const api = "https://api.workos.com";
  const allowed = new Set([
    `GET ${api}/user_management/${client}/.well-known/openid-configuration`,
    `GET ${api}/sso/jwks/${client}`,
    `POST ${api}/user_management/authenticate`,
  ]);
  return async (request) => {
    if (!allowed.has(`${request.method} ${request.url}`)) throw new Error("Unexpected staging request");
    const post = request.method === "POST";
    return send(request.url, {
      method: request.method,
      redirect: "manual",
      signal: AbortSignal.timeout(10_000),
      ...(post && { headers: { "Content-Type": "application/json" }, body: await request.text() }),
    });
  };
}

export async function serveStaging({ folder, port, client }) {
  // Wrangler runs the build command relative to the launching process.
  process.chdir(here);
  process.env.WRANGLER_HIDE_BANNER = "true";
  process.env.WRANGLER_SEND_METRICS = "false";
  const { unstable_startWorker } = await import("wrangler");
  const worker = await unstable_startWorker({
    config: join(here, "wrangler.jsonc"),
    env: "local",
    bindings: {
      WORKOS_API: { type: "plain_text", value: "https://api.workos.com" },
      WORKOS_CLIENT_ID: { type: "plain_text", value: client },
    },
    dev: {
      server: { hostname: "127.0.0.1", port },
      persist: folder,
      logLevel: "error",
      watch: false,
      inspector: false,
      outboundService: stagingFetch(client),
    },
  });
  await worker.ready;
  return { url: (await worker.url).origin, stop: () => worker.dispose() };
}
