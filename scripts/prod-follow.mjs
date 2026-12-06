import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { chdir } from "node:process";
import { fileURLToPath } from "node:url";
import { isProductionRevision, productionGatePassed } from "./productionGate.mjs";
import { assertProductionTarget, autoReleaseAttemptFile, localProductionDocker, productionReleaseInvocation } from "./productionTarget.mjs";

async function liveRevision() {
  let response;
  try {
    response = await fetch("http://127.0.0.1:3001/proxy-health", { signal: AbortSignal.timeout(5_000) });
  } catch {
    return null;
  }
  if (!response.ok) return null;
  const slot = (await response.text()).trim();
  if (slot !== "blue" && slot !== "green") throw new Error("Production proxy did not name an active slot.");
  const { args, env } = localProductionDocker([
    "inspect", "--type", "container", "--format", '{{index .Config.Labels "org.opencontainers.image.revision"}}',
    `tcgplayer-automation-web-prod-${slot}`,
  ]);
  return execFileSync("docker", args, { env, encoding: "utf8", timeout: 15_000 }).trim();
}

function lastAttempt() {
  try {
    return readFileSync(autoReleaseAttemptFile, "utf8").trim();
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

async function main() {
  chdir(fileURLToPath(new URL("../", import.meta.url)));
  assertProductionTarget();
  const current = await liveRevision();
  if (current === null) return; // An intentionally stopped stack stays stopped.
  const remote = execFileSync("git", ["ls-remote", "--exit-code", "origin", "refs/heads/master"], {
    encoding: "utf8", timeout: 30_000,
  });
  const [revision] = remote.split(/\s+/);
  if (!isProductionRevision(revision)) throw new Error("Could not identify origin/master.");
  if (revision === current || revision === lastAttempt()) return;
  if (!(await productionGatePassed(revision))) {
    console.log(`Waiting for a successful production gate for ${revision}.`);
    return;
  }

  console.log(`Automatically releasing checked master revision ${revision}.`);
  const { executable, args } = productionReleaseInvocation({ approvedRevision: revision });
  const result = spawnSync(executable, args, { stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status === 75) return; // A competing release or newer commit will be checked next time.
  if (result.status !== 0) throw new Error(`Automatic release of ${revision} failed; inspect this log before retrying manually.`);
  if (await liveRevision() !== revision) throw new Error(`The live app does not report the expected release ${revision}.`);
  console.log(`Automatically deployed ${revision}.`);
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
