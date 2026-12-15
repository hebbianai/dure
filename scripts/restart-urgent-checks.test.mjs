import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { URGENT_LABEL } from "./hosted-macos-turn.mjs";
import { STOP_LIMIT_MS } from "./lib/pull-request-runs.mjs";
import { WAIT_LIMIT_MS, restartPlan, restartUrgentChecks } from "./restart-urgent-checks.mjs";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const workflowOf = (name) => parse(readFileSync(resolve(root, ".github/workflows", name), "utf8"));
const repository = "hebbianai/dure";
const head = "a".repeat(40);
const job = (name, status, conclusion = null) => ({ name, status, conclusion });
const joined = job("Hosted macOS turn / Join the line", "completed", "success");
const inLine = job("Hosted macOS turn / Wait for its turn", "pending");
const run = (overrides = {}) => ({ id: 5, status: "pending", html_url: "https://github.com/run/5", ...overrides });

describe("what a run needs when its pull request becomes urgent", () => {
  it("is a restart only while it stands in the line without a runner", () => {
    expect(restartPlan({ run: run(), jobs: [joined, inLine] })).toBe("restart");
    // At the front it reads the label itself; after its turn it needs nothing.
    for (const status of ["in_progress", "queued", "completed"]) {
      expect(restartPlan({ run: run(), jobs: [joined, { ...inLine, status }] }), status).toBe("nothing");
    }
    expect(restartPlan({ run: run(), jobs: [job("Hosted macOS turn", "completed", "skipped")] })).toBe("nothing");
    expect(restartPlan({ run: run({ status: "completed" }), jobs: [joined, inLine] })).toBe("nothing");
    expect(restartPlan({ run: undefined, jobs: [] })).toBe("nothing");
  });

  it("is another look until the run has joined a line or not", () => {
    for (const jobs of [[], [job("Select public checks", "in_progress")], [{ ...joined, status: "in_progress", conclusion: null }], [joined]]) {
      expect(restartPlan({ run: run(), jobs })).toBe("look again");
    }
  });
});

describe("restarting the checks of an urgent pull request", () => {
  function fakeGitHub(jobs) {
    const calls = [];
    const state = { status: "pending", looks: 0, stops: true, head, afterCancel: null };
    const api = (route) => {
      if (route === `repos/${repository}/pulls/1650`) return { head: { sha: state.head } };
      if (route.includes("/actions/workflows/")) {
        expect(route).toBe(`repos/${repository}/actions/workflows/public-repository.yml/runs?event=pull_request&head_sha=${head}&per_page=1`);
        return { workflow_runs: [run({ status: state.status })] };
      }
      if (route.includes("/jobs?")) {
        const listed = jobs[Math.min(state.looks, jobs.length - 1)];
        state.looks += 1;
        return { total_count: listed.length, jobs: listed };
      }
      return run({ status: state.status });
    };
    const gh = (args) => {
      calls.push(args.join(" "));
      if (args[1] === "cancel" && state.stops) state.status = "completed";
      if (args[1] === "cancel" && state.afterCancel) state.head = state.afterCancel;
    };
    return { calls, state, start: () => restartUrgentChecks({ api, gh, repository, pullRequest: "1650", sleep: async () => {} }) };
  }

  it("cancels the waiting run and starts all of it again, so that it joins a line anew", async () => {
    const github = fakeGitHub([[], [joined], [joined, inLine]]);
    expect(await github.start()).toContain("https://github.com/run/5");
    // Not --failed: that would keep the line the first attempt chose.
    expect(github.calls).toEqual([`run cancel 5 --repo ${repository}`, `run rerun 5 --repo ${repository}`]);
  });

  it("leaves a run alone that doesn't stand in the line", async () => {
    const github = fakeGitHub([[joined, { ...inLine, status: "in_progress" }]]);
    expect(await github.start()).toContain("nothing was restarted");
    expect(github.calls).toEqual([]);
  });

  it("leaves the checks of a push alone that came in the meantime", async () => {
    // The old run shares the pull request's concurrency group and would cancel them.
    const github = fakeGitHub([[joined, inLine]]);
    github.state.afterCancel = "c".repeat(40);
    expect(await github.start()).toContain("A newer push");
    expect(github.calls).toEqual([`run cancel 5 --repo ${repository}`]);
  });

  it("says so when the run never gets that far, or does not stop", async () => {
    await expect(fakeGitHub([[joined]]).start()).rejects.toThrow(/by hand/);
    const stuck = fakeGitHub([[joined, inLine]]);
    stuck.state.stops = false;
    await expect(stuck.start()).rejects.toThrow(/did not stop/);
    expect(stuck.calls).toHaveLength(1);
  });
});

describe("the urgent pull request workflow", () => {
  const text = readFileSync(resolve(root, ".github/workflows/urgent-pull-request.yml"), "utf8");
  const workflow = parse(text);
  const { restart, unlabel } = workflow.jobs;

  it("acts on the label and on closing, with the rights each needs", () => {
    expect(workflow.on).toEqual({ pull_request: { types: ["labeled", "closed"] } });
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(Object.keys(workflow.jobs)).toEqual(["restart", "unlabel"]);
    expect(restart.permissions).toEqual({ actions: "write", contents: "read" });
    expect(unlabel.permissions).toEqual({ "pull-requests": "write" });
    const runs = (job, { action, label = null, labels = [], state = "open", repository: where = repository, from = where, actor = "maintainer" }) =>
      runInNewContext(job.if.replaceAll("github.event.pull_request.labels.*.name", "labels"), {
        labels,
        contains: (list, name) => list.includes(name),
        github: { repository: where, actor, event: { action, label: { name: label }, pull_request: { state, head: { repo: { full_name: from } } } } },
      });
    expect(runs(restart, { action: "labeled", label: URGENT_LABEL })).toBe(true);
    expect(runs(restart, { action: "labeled", label: "bug", labels: [URGENT_LABEL] })).toBe(false);
    expect(runs(restart, { action: "labeled", label: URGENT_LABEL, state: "closed" })).toBe(false);
    expect(runs(restart, { action: "labeled", label: URGENT_LABEL, repository: "someone/dure" })).toBe(false);
    expect(runs(restart, { action: "labeled", label: URGENT_LABEL, from: "someone/dure" })).toBe(false);
    expect(runs(restart, { action: "labeled", label: URGENT_LABEL, actor: "dependabot[bot]" })).toBe(false);
    expect(runs(restart, { action: "closed", label: URGENT_LABEL })).toBe(false);
    expect(runs(unlabel, { action: "closed", labels: ["bug", URGENT_LABEL] })).toBe(true);
    expect(runs(unlabel, { action: "closed", labels: ["bug"] })).toBe(false);
    expect(runs(unlabel, { action: "labeled", labels: [URGENT_LABEL] })).toBe(false);
    expect(runs(unlabel, { action: "closed", labels: [URGENT_LABEL], from: "someone/dure" })).toBe(false);
    expect(runs(unlabel, { action: "closed", labels: [URGENT_LABEL], actor: "dependabot[bot]" })).toBe(false);
    expect(runs(unlabel, { action: "closed", labels: [URGENT_LABEL], repository: "someone/dure" })).toBe(false);
    expect(unlabel.steps[0].run).toContain(`/labels/${encodeURIComponent(URGENT_LABEL)}`);
  });

  it("never runs anything from the pull request, whose token here can write", () => {
    const checkouts = Object.values(workflow.jobs)
      .flatMap((job) => job.steps)
      .filter((step) => step.uses?.startsWith("actions/checkout@"));
    expect(checkouts).toHaveLength(1);
    expect(checkouts[0].with).toEqual({
      ref: "${{ github.event.repository.default_branch }}",
      "persist-credentials": false,
      "sparse-checkout": "scripts",
    });
    // Nothing the pull request's author writes reaches a shell.
    for (const step of Object.values(workflow.jobs).flatMap((job) => job.steps)) expect(step.run ?? "").not.toContain("${{");
    expect(text).not.toMatch(/pull_request\.(?:title|body|head\.(?:ref|label))/);
  });

  it("starts the script with what it needs, and gives it time for both of its waits", () => {
    const { run, env } = restart.steps.at(-1);
    expect(run).toBe("node scripts/restart-urgent-checks.mjs");
    expect(existsSync(resolve(root, run.split(" ")[1]))).toBe(true);
    expect(env).toEqual({ GH_TOKEN: "${{ github.token }}", PULL_REQUEST: "${{ github.event.pull_request.number }}" });
    expect(unlabel.steps[0].env.GH_TOKEN).toBe("${{ github.token }}");
    // Cut off after the cancellation, it would leave the checks cancelled.
    // Both waits, and five minutes for the job's setup.
    expect(restart["timeout-minutes"] * 60_000).toBeGreaterThanOrEqual(WAIT_LIMIT_MS + STOP_LIMIT_MS + 5 * 60_000);
  });

  it("waits for no event that GitHub blocks on a public repository", () => {
    // Such a workflow never starts and leaves a red run for every event.
    for (const file of readdirSync(resolve(root, ".github/workflows")).filter((name) => /\.ya?ml$/.test(name))) {
      const { on } = workflowOf(file);
      expect(typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on), file).not.toContain("pull_request_target");
    }
  });

  it("finds the waiting job under the name the turn gives it", () => {
    expect(workflowOf("hosted-macos-turn.yml").jobs.wait.name).toBe("Wait for its turn");
  });
});
