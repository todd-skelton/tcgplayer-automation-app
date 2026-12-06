const workflowRuns = "https://api.github.com/repos/todd-skelton/tcgplayer-automation-app/actions/workflows/production-release.yml/runs";

export function isProductionRevision(value) {
  return typeof value === "string" && /^[a-f0-9]{40}$/.test(value);
}

export async function productionGatePassed(revision, request = fetch) {
  if (!isProductionRevision(revision)) throw new Error("Expected a full production commit SHA.");
  const url = new URL(workflowRuns);
  url.search = new URLSearchParams({ branch: "master", event: "push", head_sha: revision, per_page: "1" });
  const response = await request(url, {
    headers: { Accept: "application/vnd.github+json" },
    signal: AbortSignal.timeout(15_000),
  });
  if (!response.ok) throw new Error(`GitHub release gate lookup failed: HTTP ${response.status}.`);
  const { workflow_runs } = await response.json();
  if (!Array.isArray(workflow_runs)) throw new Error("Unexpected GitHub release gate response.");
  const [run] = workflow_runs;
  return run?.head_sha === revision && run.head_branch === "master" && run.event === "push" &&
    run.status === "completed" && run.conclusion === "success";
}
