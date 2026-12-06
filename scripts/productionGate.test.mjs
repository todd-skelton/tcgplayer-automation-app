import assert from "node:assert/strict";
import { test } from "node:test";
import { productionGatePassed } from "./productionGate.mjs";

const revision = "a".repeat(40);
const passed = {
  head_sha: revision, head_branch: "master", event: "push", status: "completed", conclusion: "success",
};
const response = (...workflow_runs) => ({ ok: true, json: async () => ({ workflow_runs }) });

test("look up only the production workflow for the exact master revision without a token", async () => {
  assert.equal(await productionGatePassed(revision, async (url, options) => {
    assert.equal(url.origin, "https://api.github.com");
    assert.match(url.pathname, /\/workflows\/production-release\.yml\/runs$/);
    assert.deepEqual(Object.fromEntries(url.searchParams), {
      branch: "master", event: "push", head_sha: revision, per_page: "1",
    });
    assert.equal(options.headers.Authorization, undefined);
    return response(passed);
  }), true);
});

test("missing, stale, unrelated, incomplete and failed runs do not release", async () => {
  assert.equal(await productionGatePassed(revision, async () => response()), false);
  for (const run of [
    { head_sha: "b".repeat(40) }, { head_branch: "topic" }, { event: "pull_request" },
    { status: "in_progress" }, { conclusion: "failure" },
  ]) {
    assert.equal(await productionGatePassed(revision, async () => response({ ...passed, ...run })), false);
  }
});

test("lookup errors or malformed responses fail closed", async () => {
  await assert.rejects(productionGatePassed("HEAD", () => assert.fail("unexpected request")), /full production commit/);
  await assert.rejects(productionGatePassed(revision, async () => ({ ok: false, status: 403 })), /HTTP 403/);
  await assert.rejects(productionGatePassed(revision, async () => ({ ok: true, json: async () => ({}) })), /Unexpected GitHub/);
});
