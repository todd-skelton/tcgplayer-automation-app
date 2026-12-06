import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  assertProductionTarget,
  confirmLiveRevision,
  localProductionDocker,
  productionReleaseInvocation,
  requiresProductionTarget,
} from "./productionTarget.mjs";

const home = join(tmpdir(), "operator");
const production = {
  platform: "linux",
  host: "ms-a2-1",
  cwd: join(home, "src/todd-skelton/tcgplayer-automation-app"),
  home,
};

test("production can only start from the dedicated Linux production checkout", () => {
  for (const command of ["deploy", "update", "start", "restart"]) {
    assert.equal(requiresProductionTarget(command), true);
  }
  for (const command of ["stop", "logs", "status", "shell", "clean"]) {
    assert.equal(requiresProductionTarget(command), false);
  }
  assert.doesNotThrow(() => assertProductionTarget(production));
  for (const wrong of [{ platform: "win32" }, { host: "other-linux" }, { cwd: join(home, "dev") }]) {
    assert.throws(() => assertProductionTarget({ ...production, ...wrong }), /Production command blocked/);
  }
});

test("production Docker ignores host and context overrides without mutating caller environment", () => {
  const env = { DOCKER_HOST: "tcp://docker.example:2376", DOCKER_CONTEXT: "other", COMPOSE_PROFILES: "blue" };
  assert.deepEqual(localProductionDocker(["compose", "up"], env), {
    args: ["--host", "unix:///var/run/docker.sock", "compose", "up"],
    env: { COMPOSE_PROFILES: "blue" },
  });
  assert.equal(env.DOCKER_CONTEXT, "other");
});

test("both release origins use the same guarded command on the mini PC", () => {
  const local = productionReleaseInvocation(production);
  const remote = productionReleaseInvocation({ platform: "win32", host: "xps" });
  assert.equal(local.executable, "sh");
  assert.equal(local.args[0], "-c");
  const script = local.args[1];
  assert.deepEqual(remote, { executable: "ssh", args: ["-o", "BatchMode=yes", "minipc", script] });
  assert.match(script, /hostname.*ms-a2-1/);
  assert.match(script, /cd "\$HOME\/src\/todd-skelton\/tcgplayer-automation-app"/);
  assert.match(script, /flock -n 9/);
  assert.match(script, /git fetch origin master\ngit merge --ff-only origin\/master\nnpm run prod:update$/);
});

test("automatic releases lock, recheck, and attempt only the approved revision", () => {
  const revision = "a".repeat(40);
  const { args } = productionReleaseInvocation({ ...production, approvedRevision: revision });
  const script = args[1];
  assert.match(script, /flock -n 9/);
  assert.ok(script.indexOf("flock -n 9") < script.indexOf("git fetch origin master"));
  assert.ok(script.includes(`if [ "$head" != ${revision} ]; then`));
  assert.ok(script.includes(`git merge --ff-only ${revision}\nprintf '%s\\n' ${revision} > .git/tcgplayer-auto-release-attempt\nnpm run prod:update`));
  assert.throws(() => productionReleaseInvocation({ approvedRevision: "HEAD" }), /full approved release SHA/);
});

test("the check verifies the target checkout without fetching, merging or deploying", () => {
  const { args } = productionReleaseInvocation({ ...production, check: true });
  assert.match(args[1], /git status --porcelain/);
  assert.match(args[1], /git rev-parse --short HEAD/);
  assert.doesNotMatch(args[1], /git (fetch|merge)|npm run|docker /);
});

test("live confirmation tolerates an interrupted probe and a stale nginx slot", async () => {
  let attempts = 0;
  await confirmLiveRevision("new", async () => {
    attempts++;
    if (attempts === 1) throw new Error("old connection closed during reload");
    return attempts === 2 ? "old" : "new";
  }, async () => {});
  assert.equal(attempts, 3);
});

test("live confirmation still fails if the expected revision never serves", async () => {
  let attempts = 0;
  await assert.rejects(confirmLiveRevision("new", async () => {
    attempts++;
    return "old";
  }, async () => {}), /does not report the expected release new/);
  assert.equal(attempts, 6);
});
