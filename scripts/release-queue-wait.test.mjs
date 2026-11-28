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

  it("refuses an unbounded job listing", () => {
    const routes = { [`repos/${repository}/actions/runs/1`]: run(1) };
    for (let page = 1; page <= 6; page += 1) {
      routes[jobsRoute(1, page)] = { total_count: 1000, jobs: [macJob("2026-11-29T00:00:00Z", "2026-11-29T00:00:01Z")] };
    }
    const { api, requested } = fakeApi(routes);
    expect(() => releaseQueueWaitSummary({ api, repository, releaseRunId: "1", sourceSha: "" })).toThrow(
      /more than 5 pages/,
    );
    expect(requested).not.toContain(jobsRoute(1, 6));
  });

  it("runs last in every release, on Linux, read-only and never failing or cancelling the run", () => {
    const job = release.jobs["queue-wait"];
    const others = Object.keys(release.jobs).filter((name) => name !== "queue-wait");
    expect([...job.needs].sort()).toEqual(others.sort());
    // Also after a cancelled release, whose stalled wait matters most; never in a fork.
    expect(job.if).toBe("always() && github.repository == 'hebbianai/dure'");
    expect(job["runs-on"]).toBe("ubuntu-24.04");
    expect(job.permissions).toEqual({ actions: "read", contents: "read" });
    // Publication requires a successful release run, and a job timeout ends as
    // cancelled: every step is bounded below the job timeout and cannot fail.
    expect(job["continue-on-error"]).toBe(true);
    for (const step of job.steps) {
      expect(step["continue-on-error"], step.name ?? step.uses).toBe(true);
      expect(step["timeout-minutes"], step.name ?? step.uses).toBeGreaterThan(0);
    }
    const stepMinutes = job.steps.reduce((total, step) => total + step["timeout-minutes"], 0);
    expect(stepMinutes).toBeLessThan(job["timeout-minutes"]);
    const report = job.steps.at(-1);
    expect(report.run).toMatch(
      /^timeout 90 node scripts\/release-queue-wait\.mjs "\$GITHUB_RUN_ID" "\$SOURCE_SHA" \|\|\s+echo "::warning::/,
    );
    expect(report.env).toEqual({
      GH_TOKEN: "${{ github.token }}",
      SOURCE_SHA: "${{ needs.source.outputs.source_sha }}",
    });
    expect(JSON.stringify(job)).not.toContain("secrets.");
  });
});
