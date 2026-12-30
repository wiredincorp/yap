// The whole service on this PC: the Worker, its database and a test sign-in.
//   node dev/local.mjs [--fresh] [--empty] [--staging] [--port 8798]
// With --staging one signs in at WorkOS for real, in yap's staging environment.
// It knows this PC only by http://127.0.0.1:8798, so the port has to stay.
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { parseArgs } from "node:util";
import { startProvider } from "./workos.mjs";
import { serveStaging } from "./staging-worker.mjs";
import { databaseFile, here, migrate, serve } from "./wrangler.mjs";

const { values } = parseArgs({
  options: {
    fresh: { type: "boolean" },
    empty: { type: "boolean" },
    staging: { type: "boolean" },
    port: { type: "string", default: "8798" },
    folder: { type: "string", default: join(here, ".local") },
  },
});
// The client ID is no secret: every sign-in shows it in the browser's address.
const staging = JSON.parse(readFileSync(join(here, "dev", "staging.json"), "utf8"));
if (values.staging && !staging.client) throw new Error("dev/staging.json has no client ID yet: see docs/WORKOS-AUTHKIT.md");
// Real people's IDs and made-up ones stay apart.
const folder = resolve(values.staging ? `${values.folder}-staging` : values.folder);
if (values.fresh) rmSync(folder, { recursive: true, force: true });
console.log("Setting up the database …");
migrate(folder);
const database = new DatabaseSync(databaseFile(folder));
if (!values.empty && !database.prepare("SELECT 1 FROM presets LIMIT 1").get()) {
  const cargo = join(homedir(), ".cargo", "bin", "cargo");
  const how = ["run", "--quiet", "--package", "yap-community", "--example", "seed"];
  const seed = execFileSync(cargo, how, { cwd: join(here, ".."), maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] });
  database.exec(seed.toString());
  console.log("Put in the demo's presets.");
}
database.close();
const provider = values.staging ? undefined : await startProvider();
const port = Number(values.port);
const worker = provider
  ? await serve({ port, folder, vars: { WORKOS_API: provider.url } })
  : await serveStaging({ port, folder, client: staging.client });
console.log(`Ready at ${worker.url}, signing in ${provider ? "as anyone" : "at WorkOS"}. Ctrl+C stops it.`);
const stop = async () => {
  await worker.stop();
  provider?.close();
  process.exit(0);
};
process.on("SIGINT", stop);
process.on("SIGTERM", stop);
