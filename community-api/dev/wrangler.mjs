// Runs Wrangler against a database in a folder of this PC. Nothing here ever
// asks Cloudflare for anything.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, globSync } from "node:fs";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const here = fileURLToPath(new URL("..", import.meta.url));

/** The one of this project, or else the one installed for everything. */
function find() {
  const inside = "node_modules/wrangler/wrangler-dist/cli.js";
  const own = join(here, inside);
  if (existsSync(own)) return own;
  const roots = (process.env.PATH ?? "").split(process.platform === "win32" ? ";" : ":");
  for (const root of roots) {
    for (const place of [join(root, inside), join(dirname(root), "lib", inside)]) {
      if (existsSync(place)) return place;
    }
  }
  throw new Error('Wrangler is missing: "npm ci" here, or "npm install --global wrangler"');
}

const cli = find();
const env = { ...process.env, WRANGLER_SEND_METRICS: "false", CLOUDFLARE_API_TOKEN: "", CI: "true" };

export function migrate(folder) {
  const how = ["d1", "migrations", "apply", "DB", "--local", "--env", "local", "--persist-to", folder];
  execFileSync(process.execPath, ["--no-warnings", cli, ...how], { cwd: here, env, stdio: ["ignore", "pipe", "inherit"] });
}

/** Where Wrangler keeps the database of a folder. */
export function databaseFile(folder) {
  const files = globSync("v3/d1/**/*.sqlite", { cwd: folder }).filter((file) => !file.endsWith("metadata.sqlite"));
  if (files.length !== 1) throw new Error(`there are ${files.length} databases in ${folder}`);
  return join(folder, files[0]);
}

export function freePort() {
  return new Promise((done) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });
}

/** Starts the Worker and waits until it answers. */
export async function serve({ port, folder, vars = {}, log = "error", main = "src/index.ts" }) {
  const how = ["dev", main, "--env", "local", "--ip", "127.0.0.1", "--port", String(port)];
  how.push("--inspector-port", String(await freePort()), "--persist-to", folder, "--log-level", log);
  for (const [key, value] of Object.entries(vars)) how.push("--var", `${key}:${value}`);
  const child = spawn(process.execPath, ["--no-warnings", cli, ...how], {
    cwd: here,
    env,
    stdio: ["ignore", log === "error" ? "pipe" : "inherit", "pipe"],
  });
  let said = "";
  child.stdout?.on("data", (part) => (said += part));
  child.stderr.on("data", (part) => (said += part));
  const url = `http://127.0.0.1:${port}`;
  const stop = () => {
    if (child.exitCode !== null) return;
    if (process.platform === "win32") {
      execFileSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
    } else {
      child.kill("SIGTERM");
    }
  };
  const until = Date.now() + 60_000;
  for (;;) {
    if (child.exitCode !== null) throw new Error(`Wrangler stopped:\n${said}`);
    try {
      if ((await fetch(`${url}/v1/health`)).ok) return { url, stop, said: () => said };
    } catch {}
    if (Date.now() > until) {
      stop();
      throw new Error(`the Worker doesn't answer:\n${said}`);
    }
    await new Promise((next) => setTimeout(next, 200));
  }
}
