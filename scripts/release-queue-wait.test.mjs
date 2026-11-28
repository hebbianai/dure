import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { releaseQueueWaitSummary } from "./release-queue-wait.mjs";

const repository = "hebbianai/dure";
const sourceSha = "a".repeat(40);
const release = parse(readFileSync(new URL("../.github/workflows/release.yml", import.meta.url), "utf8"));

function fakeApi(routes) {
  const requested = [];
  const api = (route) => {
    requested.push(route);
    if (!(route in routes)) throw new Error(`unexpected route ${route}`);
    return routes[route];
  };
  return { api, requested };
}

const run = (id, overrides = {}) => ({
  id,
  html_url: `https://github.com/${repository}/actions/runs/${id}`,
  created_at: "2026-11-29T00:00:00Z",
  run_started_at: "2026-11-29T00:00:00Z",
  run_attempt: 1,
  ...overrides,
});
const jobsRoute = (id, page = 1) =>
  `repos/${repository}/actions/runs/${id}/jobs?filter=latest&per_page=100&page=${page}`;
const macJob = (queued, started) => ({
  labels: ["macos-15"],
  status: "completed",
  conclusion: "success",
  created_at: queued,
  started_at: started,
});

describe("release queue wait summary", () => {
  it("reports the release run and every public CI run on its source commit", () => {
    const { api, requested } = fakeApi({
      [`repos/${repository}/actions/runs/1`]: run(1),
      [jobsRoute(1)]: { total_count: 1, jobs: [macJob("2026-11-29T00:00:00Z", "2026-11-29T02:41:00Z")] },
      [`repos/${repository}/actions/workflows/public-repository.yml/runs?head_sha=${sourceSha}&per_page=5`]: {
        workflow_runs: [
          run(2, { event: "push", conclusion: "success", run_started_at: "2026-11-29T01:02:00Z" }),
        ],
      },
      [jobsRoute(2)]: { total_count: 2, jobs: [macJob("2026-11-29T01:02:00Z", "2026-11-29T01:03:00Z")] },
      [jobsRoute(2, 2)]: { total_count: 2, jobs: [macJob("2026-11-29T01:02:00Z", "2026-11-29T01:12:00Z")] },
    });
    const summary = releaseQueueWaitSummary({ api, repository, releaseRunId: "1", sourceSha });
    expect(summary).toContain(`#### Release run [1](https://github.com/${repository}/actions/runs/1)`);
    expect(summary).toContain("| macos-15 | 1 | 2h 41m | 2h 41m |");
    expect(summary).toContain("#### Public CI (push, success) run [2]");
    expect(summary).toContain("Run start delay: 1h 02m.");
    // Both pages of the CI run's jobs are measured.
    expect(summary).toContain("| macos-15 | 2 | 10m 00s | 11m 00s |");
    expect(requested).toContain(jobsRoute(2, 2));
  });

  it("reports only the release run when no source commit was admitted", () => {
    const { api, requested } = fakeApi({
      [`repos/${repository}/actions/runs/1`]: run(1),
      [jobsRoute(1)]: { total_count: 0, jobs: [] },
    });
    const summary = releaseQueueWaitSummary({ api, repository, releaseRunId: "1", sourceSha: "" });
    expect(summary).toContain("No source commit was admitted");
    expect(requested).toHaveLength(2);
    expect(() => releaseQueueWaitSummary({ api, repository, releaseRunId: "", sourceSha })).toThrow(
      /release run id/,
    );
  });

  it("runs last in every release, on Linux, read-only and without failing the release", () => {
    const job = release.jobs["queue-wait"];
    const others = Object.keys(release.jobs).filter((name) => name !== "queue-wait");
    expect([...job.needs].sort()).toEqual(others.sort());
    expect(job.if).toBe("always()");
    expect(job["runs-on"]).toBe("ubuntu-24.04");
    expect(job.permissions).toEqual({ actions: "read", contents: "read" });
    // Publication requires a successful release run.
    expect(job["continue-on-error"]).toBe(true);
    const report = job.steps.at(-1);
    expect(report.run).toBe('node scripts/release-queue-wait.mjs "$GITHUB_RUN_ID" "$SOURCE_SHA"');
    expect(report.env).toEqual({
      GH_TOKEN: "${{ github.token }}",
      SOURCE_SHA: "${{ needs.source.outputs.source_sha }}",
    });
    expect(JSON.stringify(job)).not.toContain("secrets.");
  });
});
