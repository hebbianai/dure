import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runInNewContext } from "node:vm";
import { afterAll, describe, expect, it } from "vitest";
import { parse } from "yaml";
import { runDependabotWindowsBatch, windowsBuildPlan } from "./dependabot-windows-batch.mjs";

const repository = "hebbianai/dure";
const workflow = (file) => parse(readFileSync(new URL(`../.github/workflows/${file}`, import.meta.url), "utf8"));
const HEAD = "a".repeat(40);
const OLD_HEAD = "b".repeat(40);

const pull = (number, overrides = {}) => ({
  number,
  html_url: `https://github.com/${repository}/pull/${number}`,
  user: { login: "dependabot[bot]" },
  head: { ref: `dependabot/cargo/hmux/cargo-${number}`, sha: HEAD },
  ...overrides,
});
const windowsRun = (event, conclusion, head_sha = HEAD) => ({
  event,
  head_sha,
  status: conclusion === null ? "in_progress" : "completed",
  conclusion,
});

describe("which Dependabot pull requests need a Windows installer build", () => {
  it("starts one when the pull request run of its head was skipped", () => {
    expect(windowsBuildPlan(pull(1), [windowsRun("pull_request", "skipped")])).toEqual({
      start: true,
      reason: "has no Windows installer build of its head",
    });
  });

  it("starts one for a head the lockfile refresh pushed, which got no pull request run", () => {
    const runs = [windowsRun("pull_request", "skipped", OLD_HEAD), windowsRun("workflow_dispatch", "success", OLD_HEAD)];
    expect(windowsBuildPlan(pull(2), runs).start).toBe(true);
  });

  it("starts one again when the earlier build of its head was cancelled", () => {
    const runs = [windowsRun("pull_request", "skipped"), windowsRun("workflow_dispatch", "cancelled")];
    expect(windowsBuildPlan(pull(3), runs).start).toBe(true);
  });

  it("leaves a head that has a build, running or finished, from any event", () => {
    for (const built of [
      windowsRun("workflow_dispatch", null),
      windowsRun("workflow_dispatch", "success"),
      windowsRun("workflow_dispatch", "failure"),
      // A pull request opened before the deferral built on its own run.
      windowsRun("pull_request", "success"),
    ]) {
      const runs = [windowsRun("pull_request", "skipped", OLD_HEAD), built];
      expect(windowsBuildPlan(pull(4), runs)).toEqual({
        start: false,
        reason: "already has a Windows installer build of its head",
      });
    }
  });

  it("leaves a pull request that never touched the installer's paths", () => {
    expect(windowsBuildPlan(pull(5), [])).toEqual({
      start: false,
      reason: "does not touch the Windows installer's paths",
    });
  });
});

describe("the nightly Dependabot Windows installer batch", () => {
  const runsRoute = (branch) =>
    `repos/${repository}/actions/workflows/windows-desktop.yml/runs?branch=${encodeURIComponent(branch)}&per_page=20`;

  function batch(pulls, runsByBranch) {
    const dispatched = [];
    const result = runDependabotWindowsBatch({
      api: (route) => {
        if (route === `repos/${repository}/pulls?state=open&per_page=100`) return pulls;
        const branch = Object.keys(runsByBranch).find((candidate) => runsRoute(candidate) === route);
        if (branch === undefined) throw new Error(`unexpected route ${route}`);
        if (runsByBranch[branch] instanceof Error) throw runsByBranch[branch];
        return { workflow_runs: runsByBranch[branch] };
      },
      dispatch: (branch) => dispatched.push(branch),
      repository,
    });
    return { ...result, dispatched };
  }

  it("starts each missing build on its branch and reports every Dependabot pull request", () => {
    const deferred = pull(11);
    const built = pull(12);
    const other = pull(13, { user: { login: "komojini" }, head: { ref: "agent/roadmap-836", sha: HEAD } });
    const { summary, failures, dispatched } = batch([deferred, built, other], {
      [deferred.head.ref]: [windowsRun("pull_request", "skipped")],
      [built.head.ref]: [windowsRun("pull_request", "skipped"), windowsRun("workflow_dispatch", "success")],
    });
    expect(dispatched).toEqual([deferred.head.ref]);
    expect(failures).toBe(0);
    expect(summary).toBe(
      [
        "### Dependabot Windows installer batch",
        "",
        `- [#11](https://github.com/${repository}/pull/11) \`${deferred.head.ref}\` has no Windows installer build of its head: started.`,
        `- [#12](https://github.com/${repository}/pull/12) \`${built.head.ref}\` already has a Windows installer build of its head: nothing to start.`,
        "",
      ].join("\n"),
    );
  });

  it("keeps going after one pull request fails, and counts the failure", () => {
    const broken = pull(21);
    const deferred = pull(22);
    const { summary, failures, dispatched } = batch([broken, deferred], {
      [broken.head.ref]: new Error("HTTP 502"),
      [deferred.head.ref]: [windowsRun("pull_request", "skipped")],
    });
    expect(failures).toBe(1);
    expect(dispatched).toEqual([deferred.head.ref]);
    expect(summary).toContain(`\`${broken.head.ref}\` failed: HTTP 502`);
  });

  it("says so when no Dependabot pull request is open", () => {
    const { summary, dispatched } = batch([pull(31, { user: { login: "komojini" } })], {});
    expect(dispatched).toEqual([]);
    expect(summary).toBe("### Dependabot Windows installer batch\n\nNo Dependabot pull request is open.\n");
  });

  it("runs nightly and on demand in this repository only, with the token rights it needs", () => {
    const batchWorkflow = workflow("dependabot-windows-batch.yml");
    expect(Object.keys(batchWorkflow.on).sort()).toEqual(["schedule", "workflow_dispatch"]);
    expect(batchWorkflow.on.schedule).toHaveLength(1);
    expect(batchWorkflow.permissions).toEqual({ contents: "read" });
    const [job] = Object.values(batchWorkflow.jobs);
    expect(job.if).toBe("github.repository == 'hebbianai/dure'");
    expect(job.permissions).toEqual({ actions: "write", contents: "read", "pull-requests": "read" });
    expect(job["timeout-minutes"]).toBeGreaterThan(0);
    for (const step of job.steps.filter((step) => step.uses)) {
      expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    }
    expect(job.steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
    expect(job.steps.at(-1)).toMatchObject({
      run: "node scripts/dependabot-windows-batch.mjs",
      env: { GH_TOKEN: "${{ github.token }}" },
    });
  });
});

describe("the Windows desktop installer on Dependabot pull requests", () => {
  const windows = workflow("windows-desktop.yml");
  // GitHub expressions read a missing property as null.
  const evaluate = (job, context) =>
    runInNewContext(
      windows.jobs[job].if.replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."),
      { cancelled: () => false, needs: {}, ...context },
    );
  const pullRequest = (login) => ({ event_name: "pull_request", repository, event: { pull_request: { user: { login } } } });
  const plans = (github) => evaluate("plan", { github });

  it("skips the whole run when a Dependabot pull request opens or updates", () => {
    expect(plans(pullRequest("dependabot[bot]"))).toBe(false);
    // The nightly batch, and anyone else, builds a Dependabot branch by dispatch.
    expect(plans({ event_name: "workflow_dispatch", repository, event: {} })).toBe(true);
  });

  it("plans every other run, and builds main every night", () => {
    expect(plans(pullRequest("komojini"))).toBe(true);
    expect(windows.on.schedule).toEqual([{ cron: "17 18 * * *" }]);
    expect(plans({ event_name: "schedule", repository, event: {} })).toBe(true);
    expect(plans({ event_name: "schedule", repository: "someone/dure", event: {} })).toBe(false);
  });

  describe("a failed night", () => {
    const { report } = windows.jobs;
    const folder = mkdtempSync(join(tmpdir(), "dure-windows-night-"));
    afterAll(() => rmSync(folder, { recursive: true, force: true }));
    const reports = (github, result) =>
      evaluate("report", { always: () => true, github: { repository, ...github }, needs: { installer: { result } } });

    it("is reported, also when the build never started; other runs are not", () => {
      for (const result of ["failure", "skipped", "cancelled"]) {
        expect(reports({ event_name: "schedule" }, result), result).toBe(true);
        for (const event_name of ["pull_request", "workflow_dispatch"]) expect(reports({ event_name }, result)).toBe(false);
      }
      expect(reports({ event_name: "schedule" }, "success")).toBe(false);
      expect(reports({ event_name: "schedule", repository: "someone/dure" }, "failure")).toBe(false);
      expect(report.needs).toEqual(["plan", "macos-turn", "supply", "installer"]);
      expect(report.permissions).toEqual({ contents: "read", issues: "write" });
      for (const [name, job] of Object.entries(windows.jobs)) {
        if (name !== "report") expect(JSON.stringify(job.permissions ?? {}), name).not.toContain("write");
      }
    });

    it("opens one issue and then comments on it", () => {
      // The nightly runs of main share the step (report-failed-night.yml).
      expect(report.uses).toBe("./.github/workflows/report-failed-night.yml");
      expect(report.with.body).toContain("/actions/runs/${{ github.run_id }}");
      expect(report.with.body).toContain('only with the label "ci: macos"');
      const reporter = workflow("report-failed-night.yml");
      expect(Object.keys(reporter.on)).toEqual(["workflow_call"]);
      expect(reporter.jobs.report.permissions).toEqual({ issues: "write" });
      const [step] = reporter.jobs.report.steps;
      expect(step.env).toMatchObject({ TITLE: "${{ inputs.title }}", BODY: "${{ inputs.body }}" });
      const calls = join(folder, "calls");
      const run = (open) => {
        writeFileSync(calls, "");
        writeFileSync(join(folder, "gh"), `#!/bin/sh\necho "$@" >> "${calls}"\n[ "$1" != api ] || printf '%s' '${open}'\n`, { mode: 0o755 });
        const result = spawnSync("bash", ["-euo", "pipefail", "-c", step.run], {
          env: { ...process.env, PATH: `${folder}:${process.env.PATH}`, GH_REPO: repository, TITLE: report.with.title, BODY: "The [run](https://example.invalid/run/1) failed." },
          encoding: "utf8",
        });
        expect(result.status, result.stderr).toBe(0);
        return readFileSync(calls, "utf8");
      };
      const first = run("");
      expect(first).toContain(`issue create --title ${report.with.title} --body`);
      expect(first).toContain("https://example.invalid/run/1");
      // A stranger's issue of the same title doesn't count.
      expect(first).toContain(`api repos/${repository}/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100 --jq`);
      const next = run("12");
      expect(next).toContain("issue comment 12 --body");
      expect(next).not.toContain("issue create");
    });
  });

  it("builds in one chain, where a skipped job skips everything below it", () => {
    // GitHub skips a job without a status function in its condition when any job
    // above it was skipped, also one that it doesn't name. So no job of a build
    // may be skipped, and the decision is the plan's output alone.
    expect(windows.jobs.plan.needs).toBeUndefined();
    expect(windows.jobs["macos-turn"]).toMatchObject({ needs: "plan", if: "needs.plan.outputs.build == 'true'" });
    expect(windows.jobs.supply.needs).toBe("macos-turn");
    expect(windows.jobs.installer.needs).toBe("supply");
    for (const name of ["supply", "installer"]) expect(windows.jobs[name].if, name).toBeUndefined();
  });
});
