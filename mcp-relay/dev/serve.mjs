// Runs the relay on this PC, for the tests. Asks Cloudflare for nothing.
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL("..", import.meta.url));
const cli = join(here, "node_modules/wrangler/wrangler-dist/cli.js");

const freePort = () =>
  new Promise((done) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });

export async function serve({ port, vars = { KEY: "only-for-tests" } } = {}) {
  port ??= await freePort();
  const folder = mkdtempSync(join(tmpdir(), "yap-relay-"));
  const how = ["dev", "--env", "local", "--ip", "127.0.0.1", "--port", String(port), "--log-level", "error"];
  how.push("--inspector-port", String(await freePort()), "--persist-to", folder);
  for (const [name, value] of Object.entries(vars)) how.push("--var", `${name}:${value}`);
  const child = spawn(process.execPath, ["--no-warnings", cli, ...how], {
    cwd: here,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", CLOUDFLARE_API_TOKEN: "", CI: "true" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let said = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (part) => (said += part));
  const stop = () => {
    if (child.exitCode === null) {
      if (process.platform === "win32") execFileSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
      else child.kill("SIGTERM");
    }
    try {
      rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    } catch {}
  };
  const url = `http://127.0.0.1:${port}`;
  for (const until = Date.now() + 60_000; ; ) {
    if (child.exitCode !== null) throw new Error(`Wrangler stopped:\n${said}`);
    const there = await fetch(`${url}/health`).then((r) => r.ok, () => false);
    if (there) return { url, stop, said: () => said };
    if (Date.now() > until) {
      stop();
      throw new Error(`the relay doesn't answer:\n${said}`);
    }
    await new Promise((next) => setTimeout(next, 200));
  }
}
