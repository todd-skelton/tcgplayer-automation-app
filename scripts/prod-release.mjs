import { spawnSync } from "node:child_process";
import { productionReleaseInvocation } from "./productionTarget.mjs";

const flags = process.argv.slice(2);
if (flags.length > 1 || (flags.length === 1 && flags[0] !== "--check")) {
  console.error("Usage: npm run prod:release [-- --check]");
  process.exit(1);
}

const { executable, args } = productionReleaseInvocation({ check: flags[0] === "--check" });
const result = spawnSync(executable, args, { stdio: "inherit" });
if (result.error) console.error(`Could not start ${executable}: ${result.error.message}`);
process.exitCode = result.status ?? 1;
