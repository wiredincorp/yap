// Asks the Worker what community/tests/contract.rs asks the service in memory.
import { execFileSync, spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { hash, stage } from "../test/stage.mjs";
import { here } from "./wrangler.mjs";

const cargo = join(homedir(), ".cargo", "bin", "cargo");
const root = join(here, "..");
const it = await stage();
try {
  const how = ["run", "--quiet", "--package", "yap-community", "--example", "seed"];
  it.database.exec(execFileSync(cargo, how, { cwd: root, maxBuffer: 1 << 28 }).toString());
  const tokens = [];
  for (const who of ["one", "two", "three", "four"]) tokens.push(await it.signIn(who));
  it.run("UPDATE accounts SET role = 'moderator' WHERE id = (SELECT account_id FROM sessions WHERE token_hash = ?)", hash(tokens[3]));
  const { status } = spawnSync(cargo, ["test", "--quiet", "--package", "yap-community", "--test", "contract"], {
    cwd: root,
    stdio: "inherit",
    env: { ...process.env, YAP_COMMUNITY_TEST: [it.url, ...tokens].join(" ") },
  });
  process.exitCode = status ?? 1;
} finally {
  it.close();
}
