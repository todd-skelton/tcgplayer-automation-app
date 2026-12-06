import { homedir, hostname } from "node:os";
import { join } from "node:path";

const productionHost = "ms-a2-1";
const sshHost = "minipc";
const checkout = "src/todd-skelton/tcgplayer-automation-app";
const startsProduction = new Set(["deploy", "update", "start", "restart"]);

function onProductionHost(platform, host) {
  return platform === "linux" && host === productionHost;
}

export function requiresProductionTarget(command) {
  return startsProduction.has(command);
}

export function assertProductionTarget({
  platform = process.platform,
  host = hostname(),
  cwd = process.cwd(),
  home = homedir(),
} = {}) {
  if (!onProductionHost(platform, host) || cwd !== join(home, checkout)) {
    throw new Error(
      `Production command blocked: it must run in the dedicated checkout on the Linux mini PC (${productionHost}). ` +
      "Run npm run prod:release from either machine to release origin/master there.",
    );
  }
}

export function localProductionDocker(args, inheritedEnv = process.env) {
  const env = { ...inheritedEnv };
  delete env.DOCKER_CONTEXT;
  delete env.DOCKER_HOST;
  return { args: ["--host", "unix:///var/run/docker.sock", ...args], env };
}

export function productionReleaseInvocation({
  platform = process.platform,
  host = hostname(),
  check = false,
} = {}) {
  const release = check
    ? ["head=$(git rev-parse --short HEAD)", `printf 'Production target: ${productionHost}, master at %s (no deploy)\\n' "$head"`]
    : ["git fetch origin master", "git merge --ff-only origin/master", "npm run prod:update"];
  const command = [
    "set -eu",
    `if [ "$(uname -s)" != Linux ] || [ "$(hostname)" != ${productionHost} ]; then`,
    `  echo 'Production release blocked: expected the Linux mini PC (${productionHost}).' >&2`,
    "  exit 1",
    "fi",
    `cd "$HOME/${checkout}"`,
    "branch=$(git branch --show-current)",
    "status=$(git status --porcelain)",
    'if [ "$branch" != master ] || [ -n "$status" ]; then',
    "  echo 'Production release blocked: the mini PC deployment checkout must be clean and on master.' >&2",
    "  exit 1",
    "fi",
    ...release,
  ].join("\n");

  return onProductionHost(platform, host)
    ? { executable: "sh", args: ["-c", command] }
    : { executable: "ssh", args: ["-o", "BatchMode=yes", sshHost, command] };
}
