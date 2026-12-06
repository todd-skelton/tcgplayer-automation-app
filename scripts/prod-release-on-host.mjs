import { execFileSync, spawn } from "node:child_process";
import { isProductionRevision, productionGatePassed } from "./productionGate.mjs";
import { assertProductionTarget, confirmLiveRevision, localProductionDocker, productionReleaseInvocation } from "./productionTarget.mjs";

async function liveRevision() {
  const probe = (route) => fetch(`http://127.0.0.1:3001${route}`, {
    headers: { Connection: "close" },
    signal: AbortSignal.timeout(5_000),
  }).catch(() => null);
  const [proxy, readiness] = await Promise.all([probe("/proxy-health"), probe("/health/ready")]);
  if (!proxy?.ok || !readiness?.ok) return null;
  const slot = (await proxy.text()).trim();
  if (slot !== "blue" && slot !== "green") throw new Error("Production proxy did not name an active slot.");
  const { args, env } = localProductionDocker([
    "inspect", "--type", "container", "--format", '{{index .Config.Labels "org.opencontainers.image.revision"}}',
    `tcgplayer-automation-web-prod-${slot}`,
  ]);
  return execFileSync("docker", args, { env, encoding: "utf8", timeout: 15_000 }).trim();
}

async function main() {
  const flags = process.argv.slice(2);
  if (flags.length > 1 || (flags.length === 1 && flags[0] !== "--check")) {
    throw new Error("Usage: npm run prod:release [-- --check]");
  }
  assertProductionTarget();
  const remote = execFileSync("git", ["ls-remote", "--exit-code", "origin", "refs/heads/master"], {
    encoding: "utf8", timeout: 30_000,
  });
  const [revision] = remote.split(/\s+/);
  if (!isProductionRevision(revision)) throw new Error("Could not identify origin/master.");
  if (revision === await liveRevision()) {
    console.log(`Production already serves ${revision} (no deploy).`);
    return;
  }
  if (!(await productionGatePassed(revision))) {
    throw new Error(`Production release blocked: no successful GitHub production gate for ${revision}.`);
  }
  if (flags[0] === "--check") {
    console.log(`Production release check passed for ${revision} (no deploy).`);
    return;
  }

  console.log(`Releasing checked master revision ${revision}.`);
  const { executable, args } = productionReleaseInvocation({ approvedRevision: revision });
  const status = await new Promise((resolve, reject) => {
    const child = spawn(executable, args, { stdio: "inherit" });
    child.once("error", reject);
    child.once("close", resolve);
  });
  if (status === 75) throw new Error("Production release did not start; retry after the reported condition clears.");
  if (status !== 0) throw new Error(`Production release of ${revision} failed.`);
  await confirmLiveRevision(revision, liveRevision);
  console.log(`Deployed ${revision}.`);
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
