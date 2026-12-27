// Builds yap's own preset checks (community/) into src/rules.wasm.
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const here = join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
const cargo = existsSync(here) ? here : "cargo";
const target = "wasm32-unknown-unknown";
execFileSync(
  cargo,
  ["build", "--quiet", "--release", "--package", "yap-community-wasm", "--target", target],
  { cwd: root, stdio: "inherit" },
);
const built = join(root, "target", target, "release", "yap_community_wasm.wasm");
const kept = fileURLToPath(new URL("../src/rules.wasm", import.meta.url));
// A file written again would make Wrangler start over.
if (!existsSync(kept) || !readFileSync(kept).equals(readFileSync(built))) copyFileSync(built, kept);
