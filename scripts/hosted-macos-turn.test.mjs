import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import {
  API_RESERVE,
  isMainOrReleaseWork,
  MAIN_WAIT_LIMIT_MS,
  MAX_FAILED_CHECKS,
  nextHold,
  RECHECK_MS,
  RELEASE_WAIT_LIMIT_MS,
  reasonToWait,
  TURN_JOB_NAME,
  turnSummary,
  turnWarning,
  waitForHostedMacosTurn,
  workflowPath,
} from "./hosted-macos-turn.mjs";

const repository = "hebbianai/dure";
const MINUTE = 60_000;

const run = (id, overrides = {}) => ({
  id,
  name: "Public repository",
  path: ".github/workflows/public-repository.yml",
  event: "push",
  head_branch: "main",
  status: "in_progress",
  run_attempt: 1,
  html_url: `https://github.com/${repository}/actions/runs/${id}`,
  ...overrides,
});
const release = (id, overrides = {}) =>
  run(id, {
    name: "Release",
    path: ".github/workflows/release.yml",
    event: "workflow_dispatch",
    ...overrides,
  });
// Queued jobs list an empty runner name, and skipped jobs none at all.
const job = (label, status, overrides = {}) => ({
  labels: [label],
  status,
  conclusion: status === "completed" ? "success" : null,
  runner_name: status === "queued" ? "" : "GitHub Actions 1000000001",
  ...overrides,
});
const plan = (status) => job("ubuntu-24.04", status);
const mac = (status, overrides) => job("macos-15", status, overrides);
// The branch GitHub makes for one merge queue entry: the pull request and the
// commit it was put on top of.
const queueBranch = (number) => `gh-readonly-queue/main/pr-${number}-${"b".repeat(40)}`;
const queued = (id, overrides = {}) => run(id, { event: "merge_group", head_branch: queueBranch(id), ...overrides });
const skippedMac = mac("completed", { conclusion: "skipped", runner_name: null });
// A run whose plan selects no hosted macOS job skips the turn itself, and GitHub
// then lists the calling job under its own name, without labels or a runner.
const skippedTurn = { name: TURN_JOB_NAME, labels: [], status: "completed", conclusion: "skipped", runner_name: null };

function holdFor({ dispatches = [], pushes = [], groups = [], jobs = {}, settled = new Set() }) {
  const listed = [];
  const read = [];
  const hold = nextHold({
    listRuns: (event) => {
      listed.push(event);
      return { workflow_dispatch: dispatches, push: pushes, merge_group: groups }[event];
    },
    jobsOf: (candidate) => {
      read.push(candidate.id);
      return jobs[candidate.id];
    },
    settled,
  });
  return { hold, listed, read, settled };
}

describe("main and release work", () => {
  const PUBLIC = ".github/workflows/public-repository.yml";
  const RELEASE = ".github/workflows/release.yml";
  const work = (event, workflow, refName) => isMainOrReleaseWork({ event, workflow, refName });

  it("is the release on main, and the public checks on main or a release tag", () => {
    expect(work("workflow_dispatch", RELEASE, "main")).toBe(true);
    expect(work("push", PUBLIC, "main")).toBe(true);
    expect(work("workflow_dispatch", PUBLIC, "main")).toBe(true);
    expect(work("workflow_dispatch", PUBLIC, "v0.2.84")).toBe(true);
  });

  it("is also the public checks of main's merge queue", () => {
    expect(work("merge_group", PUBLIC, queueBranch(1574))).toBe(true);
    // Only the public checks decide what the queue merges into main.
    expect(work("merge_group", ".github/workflows/windows-desktop.yml", queueBranch(1574))).toBe(false);
    expect(work("merge_group", PUBLIC, "gh-readonly-queue/release/v0.2/pr-1574-abc")).toBe(false);
    expect(work("pull_request", PUBLIC, queueBranch(1574))).toBe(false);
  });

  it("leaves everything else to wait its turn, measurements and manual builds on main too", () => {
    expect(work("pull_request", PUBLIC, "1108/merge")).toBe(false);
    // The checks the Dependabot jobs start on a Dependabot branch are pull request work.
    expect(work("workflow_dispatch", PUBLIC, "dependabot/cargo/hmux/cargo-3b7c4cc83d")).toBe(false);
    expect(work("workflow_dispatch", PUBLIC, "agent/roadmap-836")).toBe(false);
    expect(work("workflow_dispatch", PUBLIC, "v0.2")).toBe(false);
    expect(work("workflow_dispatch", RELEASE, "agent/roadmap-836")).toBe(false);
    expect(work("workflow_dispatch", ".github/workflows/release-build-rehearsal.yml", "main")).toBe(false);
    expect(work("workflow_dispatch", ".github/workflows/windows-desktop.yml", "main")).toBe(false);
    expect(work("schedule", PUBLIC, "main")).toBe(false);
  });

  it("names the calling workflow from GITHUB_WORKFLOW_REF", () => {
    expect(workflowPath("hebbianai/dure/.github/workflows/public-repository.yml@refs/heads/main")).toBe(PUBLIC);
    expect(workflowPath("hebbianai/dure/.github/workflows/release.yml@refs/pull/1/merge")).toBe(RELEASE);
    expect(workflowPath(undefined)).toBeNull();
    expect(workflowPath("public-repository.yml")).toBeNull();
  });
});

describe("which main and release runs pull request work yields its hosted macOS jobs to", () => {
  it("holds for an unfinished release without reading its jobs or any push run", () => {
    for (const status of ["pending", "requested", "queued", "waiting", "in_progress"]) {
      const { hold, listed, read } = holdFor({ dispatches: [release(1, { status })] });
      expect(hold.run.id, status).toBe(1);
      expect(hold.reason).toBe("starts its hosted macOS jobs in stages and has not finished");
      expect(listed).toEqual(["workflow_dispatch"]);
      expect(read).toEqual([]);
    }
  });

  it("ignores finished runs", () => {
    const { hold, listed, read } = holdFor({
      dispatches: [release(1, { status: "completed" })],
      pushes: [run(3, { status: "completed" })],
    });
    expect(hold).toBeNull();
    expect(listed).toEqual(["workflow_dispatch", "push", "merge_group"]);
    expect(read).toEqual([]);
  });

  it("holds for a merge queue run until its hosted macOS jobs have runners", () => {
    const starting = holdFor({ groups: [queued(1574)], jobs: { 1574: [plan("in_progress")] } });
    expect(starting.hold.run.id).toBe(1574);
    expect(starting.hold.reason).toBe("has not started its hosted macOS jobs yet");
    expect(starting.hold.limitMs).toBe(MAIN_WAIT_LIMIT_MS);
    const waiting = holdFor({ groups: [queued(1574)], jobs: { 1574: [mac("in_progress"), mac("queued")] } });
    expect(waiting.hold.reason).toBe("has hosted macOS jobs waiting for a runner");
    const served = holdFor({ groups: [queued(1574)], jobs: { 1574: [mac("in_progress"), mac("in_progress")] } });
    expect(served.hold).toBeNull();
  });

  it("holds for a main run still queued behind the one ahead of it, before it has any job", () => {
    // Run 46667609468 waited from 14:27 to 15:22 while the main run ahead of it
    // finished; its macOS jobs appeared only then (#836).
    const ahead = run(10, { status: "in_progress" });
    const next = run(11, { status: "pending" });
    const { hold, read, settled } = holdFor({
      pushes: [next, ahead],
      jobs: { 10: [plan("completed"), mac("completed"), mac("in_progress")] },
    });
    expect(hold.run.id).toBe(11);
    expect(hold.reason).toBe("waits for the main run ahead of it, then needs hosted macOS runners");
    // Nothing to read for a run without jobs, and it never settles while it waits.
    expect(read).toEqual([]);
    expect(settled.size).toBe(0);
  });

  it("holds for a main push run whose plan job has not queued its hosted macOS jobs yet", () => {
    const { hold } = holdFor({ pushes: [run(5)], jobs: { 5: [plan("in_progress")] } });
    expect(hold.reason).toBe("has not started its hosted macOS jobs yet");
    expect(hold.run.id).toBe(5);
  });

  it("holds while any of a run's hosted macOS jobs waits for a runner, even after another started", () => {
    const { hold } = holdFor({
      dispatches: [run(6, { event: "workflow_dispatch", head_branch: "v0.2.84" })],
      jobs: { 6: [plan("completed"), mac("completed"), mac("in_progress"), mac("queued")] },
    });
    expect(hold.run.id).toBe(6);
    expect(hold.reason).toBe("has hosted macOS jobs waiting for a runner");
  });

  it("ignores dispatches on other branches, which wait their own turn", () => {
    const { hold, read } = holdFor({
      dispatches: [run(9, { event: "workflow_dispatch", head_branch: "dependabot/cargo/hmux/cargo-3b7c4cc83d" })],
      jobs: { 9: [plan("completed"), mac("queued")] },
    });
    expect(hold).toBeNull();
    expect(read).toEqual([]);
  });

  it("lets pull requests go once every hosted macOS job has a runner, and never reads that run again", () => {
    // Linux and Windows jobs never hold the hosted macOS pool.
    const jobs = { 7: [plan("completed"), mac("in_progress"), mac("completed"), job("ubuntu-24.04", "queued")] };
    const first = holdFor({ pushes: [run(7)], jobs });
    expect(first.hold).toBeNull();
    expect(first.read).toEqual([7]);
    const again = holdFor({ pushes: [run(7)], jobs, settled: first.settled });
    expect(again.hold).toBeNull();
    expect(again.read).toEqual([]);
    // A rerun queues new jobs, so its attempt is read again.
    const rerun = holdFor({
      pushes: [run(7, { run_attempt: 2 })],
      jobs: { 7: [plan("completed"), mac("queued")] },
      settled: first.settled,
    });
    expect(rerun.hold.reason).toBe("has hosted macOS jobs waiting for a runner");
  });

  it("holds for a run without a started hosted macOS job while it may still queue one", () => {
    // GitHub lists a stage's jobs one by one, so a skipped one says nothing about
    // the next.
    const { hold } = holdFor({
      pushes: [run(8)],
      jobs: { 8: [plan("completed"), skippedMac, job("ubuntu-24.04", "in_progress")] },
    });
    expect(hold.reason).toBe("has not started its hosted macOS jobs yet");
  });

  it("lets pull requests go at once when a main or queue run needs no hosted macOS job", () => {
    // A frontend change still runs its Linux checks for ten minutes.
    const jobs = [plan("completed"), skippedTurn, skippedMac, job("ubuntu-24.04", "in_progress")];
    for (const runs of [{ pushes: [run(8)] }, { groups: [queued(8)] }]) {
      const first = holdFor({ ...runs, jobs: { 8: jobs } });
      expect(first.hold).toBeNull();
      expect(holdFor({ ...runs, jobs: { 8: jobs }, settled: first.settled }).read).toEqual([]);
    }
    // The check job of a turn that does run is listed as "<name> / <check>".
    const skippedWait = { ...skippedTurn, name: `${TURN_JOB_NAME} / Wait for main and release runs` };
    const started = { ...skippedTurn, status: "in_progress", conclusion: null };
    for (const turn of [skippedWait, started]) {
      const { hold } = holdFor({ pushes: [run(8)], jobs: { 8: [plan("completed"), turn] } });
      expect(hold.reason).toBe("has not started its hosted macOS jobs yet");
    }
  });
});

function fakeGitHub({ remaining = 1000, dispatches = [], pushes = [], groups = [], jobs = {} } = {}) {
  const state = { remaining, dispatches, pushes, groups, jobs, fail: null };
  const requested = [];
  const listing = (event) =>
    `repos/${repository}/actions/runs?event=${event}&per_page=50&exclude_pull_requests=true`;
  const api = (route) => {
    requested.push(route);
    if (state.fail) throw state.fail;
    if (route === "rate_limit") return { resources: { core: { remaining: state.remaining } } };
    if (route === listing("workflow_dispatch")) return { workflow_runs: state.dispatches };
    if (route === listing("push")) return { workflow_runs: state.pushes };
    if (route === listing("merge_group")) return { workflow_runs: state.groups };
    const id = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
    if (id && state.jobs[id]) return { total_count: state.jobs[id].length, jobs: state.jobs[id] };
    throw new Error(`unexpected route ${route}`);
  };
  return { api, state, requested, listing };
}

function fakeClock(onSleep = () => {}) {
  const clock = { now: 0, sleeps: [], logs: [] };
  return {
    clock,
    now: () => clock.now,
    log: (line) => clock.logs.push(line),
    sleep: async (milliseconds) => {
      clock.sleeps.push(milliseconds);
      clock.now += milliseconds;
      onSleep(clock.sleeps.length);
    },
  };
}

describe("the first look, before a run joins the queue", () => {
  it("lets the jobs start when no main or release run needs hosted macOS runners", () => {
    const github = fakeGitHub({ pushes: [run(1, { status: "completed" })] });
    expect(reasonToWait({ api: github.api, repository })).toBeNull();
  });

  it("names the run that goes first", () => {
    const github = fakeGitHub({ dispatches: [release(2)] });
    expect(reasonToWait({ api: github.api, repository })).toBe(
      "Release run 2 (workflow_dispatch on main) starts its hosted macOS jobs in stages and has not finished",
    );
  });

  it("names the merge queue run that goes first", () => {
    const github = fakeGitHub({ groups: [queued(1574)], jobs: { 1574: [plan("in_progress")] } });
    expect(reasonToWait({ api: github.api, repository })).toBe(
      `Public repository run 1574 (merge_group on ${queueBranch(1574)}) has not started its hosted macOS jobs yet`,
    );
  });

  it("joins the queue when it cannot tell, instead of starting beside a release", () => {
    const failing = fakeGitHub({ dispatches: [release(3)] });
    failing.state.fail = new Error("HTTP 502");
    expect(reasonToWait({ api: failing.api, repository })).toBe("the check failed: HTTP 502");
    const low = fakeGitHub({ remaining: API_RESERVE - 1, dispatches: [release(3)] });
    expect(reasonToWait({ api: low.api, repository })).toBe(
      `the check failed: only ${API_RESERVE - 1} API requests remain this hour`,
    );
    // The budget itself is free to read, so nothing else was spent.
    expect(low.requested).toEqual(["rate_limit"]);
  });
});

describe("waiting for the hosted macOS turn", () => {
  const wait = (github, clock, since = 0) =>
    waitForHostedMacosTurn({ api: github.api, repository, since, ...clock });

  it("ends at once when the turn came while the run was queued behind another", async () => {
    const github = fakeGitHub({ pushes: [run(1, { status: "completed" })] });
    const clock = fakeClock();
    clock.clock.now = 80 * MINUTE;
    const result = await wait(github, clock);
    expect(result).toEqual({ outcome: "turn", detail: null, waitedMs: 80 * MINUTE, heldBy: [] });
    expect(clock.clock.sleeps).toEqual([]);
    expect(turnWarning(result)).toBeNull();
    expect(turnSummary(result)).toBe(
      "### Hosted macOS turn\n\nNo main or release run was ahead any more when this job checked, 1h 20m after the run asked for its turn.\n",
    );
  });

  it("waits until the release finishes and main CI has its runners", async () => {
    const github = fakeGitHub({ dispatches: [release(10)], pushes: [run(11)], jobs: { 11: [plan("in_progress")] } });
    const clock = fakeClock((sleeps) => {
      if (sleeps === 1) github.state.dispatches = [release(10, { status: "completed" })];
      if (sleeps === 2) github.state.jobs[11] = [plan("completed"), mac("in_progress"), mac("in_progress")];
    });
    const result = await wait(github, clock);
    expect(result.outcome).toBe("turn");
    expect(RECHECK_MS).toBe(5 * MINUTE);
    expect(result.waitedMs).toBe(2 * RECHECK_MS);
    expect(clock.clock.sleeps).toEqual([RECHECK_MS, RECHECK_MS]);
    expect(clock.clock.logs).toEqual([
      "Release run 10 (workflow_dispatch on main) starts its hosted macOS jobs in stages and has not finished; checking again in 5m 00s.",
      "Public repository run 11 (push on main) has not started its hosted macOS jobs yet; checking again in 5m 00s.",
    ]);
    // While the release held, no push run was listed and no jobs were read.
    expect(github.requested.slice(0, 2)).toEqual(["rate_limit", github.listing("workflow_dispatch")]);
    expect(turnSummary(result)).toBe(
      [
        "### Hosted macOS turn",
        "",
        "Waited 10m 00s while these runs went first:",
        "",
        `- Release run [10](https://github.com/${repository}/actions/runs/10) (workflow_dispatch on \`main\`) starts its hosted macOS jobs in stages and has not finished`,
        `- Public repository run [11](https://github.com/${repository}/actions/runs/11) (push on \`main\`) has not started its hosted macOS jobs yet`,
        "",
      ].join("\n"),
    );
  });

  it("keeps waiting for a release whose build is still queued after 90 minutes", async () => {
    // Release run 47824758361 (v0.2.97) was still waiting for a runner for its
    // macOS build 2 h 50 min after it started, and thirteen waits that ended
    // after 90 minutes had let their macOS jobs go by then (#1379).
    const github = fakeGitHub({ dispatches: [release(12)] });
    const clock = fakeClock((sleeps) => {
      if (sleeps * RECHECK_MS === 180 * MINUTE) github.state.dispatches = [];
    });
    const result = await wait(github, clock);
    expect(result).toMatchObject({ outcome: "turn", waitedMs: 180 * MINUTE });
  });

  it("stops waiting for a release after its limit and lets the jobs start with a warning", async () => {
    const github = fakeGitHub({ dispatches: [release(13)] });
    const clock = fakeClock();
    const result = await wait(github, clock);
    expect(result.outcome).toBe("timeout");
    expect(result.waitedMs).toBe(RELEASE_WAIT_LIMIT_MS);
    expect(clock.clock.sleeps).toEqual(Array(RELEASE_WAIT_LIMIT_MS / RECHECK_MS).fill(RECHECK_MS));
    expect(turnWarning(result)).toBe("Stopped waiting after 5h 00m. This run's hosted macOS jobs start now.");
    expect(turnSummary(result)).toContain("Waited 5h 00m while these runs went first:");
  });

  it("stops waiting for main runs sooner, counting the time queued behind other waiting runs", async () => {
    // Merges can keep a main run pending all day, so each pull request yields to
    // them for 90 minutes in all and not once per place in the queue.
    const github = fakeGitHub({ pushes: [run(14, { status: "pending" })] });
    const fromStart = await wait(github, fakeClock());
    expect(fromStart).toMatchObject({ outcome: "timeout", waitedMs: MAIN_WAIT_LIMIT_MS });
    const clock = fakeClock();
    clock.clock.now = MAIN_WAIT_LIMIT_MS - MINUTE;
    const queued = await wait(github, clock);
    expect(queued).toMatchObject({ outcome: "timeout", waitedMs: MAIN_WAIT_LIMIT_MS });
    expect(clock.clock.sleeps).toEqual([MINUTE]);
  });

  it("keeps waiting through a failed check and gives up only after several in a row", async () => {
    const github = fakeGitHub({ dispatches: [release(15)] });
    const flaky = fakeClock((sleeps) => {
      // Every second check fails; none of them ends the wait.
      github.state.fail = sleeps % 2 === 1 ? new Error("HTTP 502") : null;
      if (sleeps === 8) github.state.dispatches = [];
    });
    expect(await wait(github, flaky)).toMatchObject({ outcome: "turn", waitedMs: 8 * RECHECK_MS });
    expect(flaky.clock.logs[1]).toBe("The check failed: HTTP 502; checking again in 5m 00s.");

    const down = fakeGitHub({ dispatches: [release(16)] });
    const clock = fakeClock(() => {
      down.state.fail = new Error("HTTP 502");
    });
    const failed = await wait(down, clock);
    expect(failed).toMatchObject({ outcome: "error", detail: "HTTP 502", waitedMs: MAX_FAILED_CHECKS * RECHECK_MS });
    expect(failed.heldBy.map((hold) => hold.run.id)).toEqual([16]);
    expect(turnWarning(failed)).toBe(
      "Stopped waiting early: HTTP 502. This run's hosted macOS jobs start now.",
    );

    const unreadable = await wait(fakeGitHub({ remaining: null }), fakeClock());
    expect(unreadable).toMatchObject({ outcome: "error", detail: "the API budget is unreadable", heldBy: [] });
    expect(turnSummary(unreadable)).toBe(
      "### Hosted macOS turn\n\nWaited 10m 00s, and every check for main and release runs failed.\n\nStopped waiting early: the API budget is unreadable. This run's hosted macOS jobs start now.\n",
    );
  });
});

describe("hosted macOS turn wiring", () => {
  const workflowsDirectory = new URL("../.github/workflows/", import.meta.url);
  const workflows = Object.fromEntries(
    readdirSync(workflowsDirectory)
      .filter((file) => file.endsWith(".yml"))
      .map((file) => [file, parse(readFileSync(new URL(file, workflowsDirectory), "utf8"))]),
  );
  const TURN = "./.github/workflows/hosted-macos-turn.yml";
  const runnerLabels = (job) => {
    const runsOn = job["runs-on"];
    const matrixKey = typeof runsOn === "string" ? runsOn.match(/^\$\{\{\s*matrix\.(\w+)\s*\}\}$/)?.[1] : null;
    if (!matrixKey) return [runsOn].flat();
    const matrix = job.strategy.matrix;
    return [...(matrix[matrixKey] ?? []), ...(matrix.include ?? []).map((entry) => entry[matrixKey])];
  };
  const onHostedMacos = (job) => runnerLabels(job).some((label) => /^macos-/i.test(label ?? ""));
  const macosJobs = (workflow) => Object.entries(workflow.jobs).filter(([, job]) => onHostedMacos(job));
  const turnsOf = (workflow, job) =>
    [job.needs ?? []].flat().filter((need) => workflow.jobs[need]?.uses === TURN);
  const callersOf = (file) =>
    Object.entries(workflows).flatMap(([caller, workflow]) =>
      Object.entries(workflow.jobs)
        .filter(([, job]) => job.uses === `./.github/workflows/${file}`)
        .map(([name, job]) => ({ file: caller, workflow, name, job })),
    );

  it("runs both jobs on Linux, read-only, with nothing but the script", () => {
    const turn = workflows["hosted-macos-turn.yml"];
    expect(Object.keys(turn.on)).toEqual(["workflow_call"]);
    expect(turn.permissions).toEqual({ contents: "read" });
    expect(Object.keys(turn.jobs)).toEqual(["check", "wait"]);
    for (const [mode, job] of Object.entries(turn.jobs)) {
      expect(job["runs-on"]).toBe("ubuntu-24.04");
      expect(job.permissions).toEqual({ actions: "read", contents: "read" });
      for (const step of job.steps) {
        expect(step.if, step.name ?? step.uses).toBeUndefined();
        if (step.uses) expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
      }
      expect(job.steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
      expect(job.steps.at(-1).run).toBe(`node scripts/hosted-macos-turn.mjs ${mode}`);
      expect(job.steps.at(-1).env.GH_TOKEN).toBe("${{ github.token }}");
    }
  });

  it("lets one run per workflow wait on a runner while the others queue without one", () => {
    // Each waiting job used to hold one of the 20 jobs the account may run at
    // once: 13 of them during the v0.2.97 release, whose own build found no free
    // place with one macOS job running (#1379).
    const { check, wait } = workflows["hosted-macos-turn.yml"].jobs;
    expect(check.concurrency).toBeUndefined();
    expect(check.outputs).toEqual({ "waiting-since": "${{ steps.turn.outputs.waiting-since }}" });
    expect(check.steps.at(-1).id).toBe("turn");
    expect(wait.needs).toBe("check");
    expect(wait.if).toBe("needs.check.outputs.waiting-since != ''");
    // Without `queue: max` a third run would cancel the second.
    expect(wait.concurrency).toEqual({ group: "hosted-macos-turn-${{ github.workflow }}", queue: "max" });
    expect(wait.steps.at(-1).env.WAITING_SINCE).toBe("${{ needs.check.outputs.waiting-since }}");
    // GitHub ends any job on a hosted runner after six hours.
    expect(wait["timeout-minutes"] * MINUTE).toBeGreaterThan(Math.max(RELEASE_WAIT_LIMIT_MS, MAIN_WAIT_LIMIT_MS));
    expect(wait["timeout-minutes"]).toBeLessThanOrEqual(360);
  });

  it("makes every hosted macOS job outside the release wait its turn", () => {
    const gated = [];
    const expectTurn = ({ file, workflow, name, job }) => {
      const turns = turnsOf(workflow, job);
      expect(turns, `${file} ${name}`).toHaveLength(1);
      expect(workflow.jobs[turns[0]].permissions, file).toEqual({ actions: "read", contents: "read" });
      gated.push(`${file} ${name}`);
    };
    for (const [file, workflow] of Object.entries(workflows)) {
      if (file === "release.yml") continue;
      for (const [name, job] of macosJobs(workflow)) {
        // A workflow that is only ever called may leave the turn to its callers,
        // so that the release can call it without one.
        const onlyCalled = Object.keys(workflow.on).join() === "workflow_call";
        if (onlyCalled && turnsOf(workflow, job).length === 0) {
          const callers = callersOf(file);
          expect(callers, file).not.toHaveLength(0);
          for (const caller of callers) if (caller.file !== "release.yml") expectTurn(caller);
        } else {
          expectTurn({ file, workflow, name, job });
        }
      }
    }
    expect(gated.sort()).toEqual([
      "linux-desktop.yml packages",
      "public-repository.yml desktop",
      "public-repository.yml hmux",
      "public-repository.yml shared-protocol",
      "release-build-rehearsal-build.yml build",
      "windows-desktop.yml supply",
    ]);
  });

  it("finds a skipped turn under the name the public checks give it", () => {
    const turns = Object.values(workflows["public-repository.yml"].jobs).filter((job) => job.uses === TURN);
    expect(turns.map((job) => job.name)).toEqual([TURN_JOB_NAME]);
  });

  it("keeps every workflow but the release to one stage of hosted macOS jobs", () => {
    // Pull requests stop yielding to a push or dispatch run once its hosted macOS
    // jobs all have runners, which holds only if they are queued together.
    for (const [file, workflow] of Object.entries(workflows)) {
      if (file === "release.yml") continue;
      const stages = new Set(macosJobs(workflow).map(([, job]) => JSON.stringify([job.needs ?? []].flat().sort())));
      expect(stages.size, file).toBeLessThanOrEqual(1);
    }
  });

  it("needs nothing but Node and the sparse scripts checkout", () => {
    // The job installs no dependencies and checks out only scripts/.
    const scripts = dirname(fileURLToPath(import.meta.url));
    const seen = new Set();
    const visit = (file) => {
      if (seen.has(file)) return;
      seen.add(file);
      expect(relative(scripts, file).startsWith(".."), file).toBe(false);
      const source = readFileSync(file, "utf8");
      for (const [, specifier] of source.matchAll(/^(?:import|export)\b[^;]*?\bfrom\s+"([^"]+)"/gms)) {
        if (specifier.startsWith(".")) visit(resolve(dirname(file), specifier));
        else expect(specifier, `${relative(scripts, file)} imports a package`).toMatch(/^node:/);
      }
    };
    visit(resolve(scripts, "hosted-macos-turn.mjs"));
    expect(seen.size).toBeGreaterThan(3);
  });

  describe("the first job", () => {
    const script = fileURLToPath(new URL("./hosted-macos-turn.mjs", import.meta.url));
    const caller = (file, refName = "main") => `${repository}/.github/workflows/${file}@refs/heads/${refName}`;
    const start = (mode, environment) => {
      const directory = mkdtempSync(join(tmpdir(), "dure-macos-turn-"));
      try {
        const output = join(directory, "output");
        const result = spawnSync(process.execPath, [script, ...mode], {
          encoding: "utf8",
          // No gh on PATH: any API request fails.
          env: { PATH: "/nonexistent", GITHUB_REPOSITORY: repository, GITHUB_OUTPUT: output, ...environment },
        });
        return { ...result, output: existsSync(output) ? readFileSync(output, "utf8") : "" };
      } finally {
        rmSync(directory, { recursive: true, force: true });
      }
    };

    it("lets main, merge queue and release work start without any request, so it never waits for itself", () => {
      for (const [event, refName] of [["push", "main"], ["merge_group", queueBranch(1574)], ["workflow_dispatch", "v0.2.84"]]) {
        const result = start(["check"], { GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: refName, GITHUB_WORKFLOW_REF: caller("public-repository.yml", refName) });
        expect(result.status, result.stderr).toBe(0);
        expect(result.output).toBe("");
        expect(result.stdout).toBe(
          `This ${event} run of .github/workflows/public-repository.yml on ${refName} is main or release work, so its hosted macOS jobs never wait.\n`,
        );
      }
    });

    it("starts the jobs of a run whose calling workflow is unknown", () => {
      for (const workflowRef of [undefined, caller("hosted-macos-turn.yml")]) {
        const result = start(["check"], { GITHUB_EVENT_NAME: "push", GITHUB_REF_NAME: "main", ...(workflowRef ? { GITHUB_WORKFLOW_REF: workflowRef } : {}) });
        expect(result.status).toBe(0);
        expect(result.output).toBe("");
        expect(result.stdout).toMatch(/^::warning::The calling workflow is unknown .*, so the hosted macOS jobs start now\.\n$/);
      }
    });

    it("sends other work to the queue with the time it asked, also when the check fails", () => {
      // The rehearsal on main is not main or release work.
      const before = Date.now();
      const result = start(["check"], { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF_NAME: "main", GITHUB_WORKFLOW_REF: caller("release-build-rehearsal.yml") });
      expect(result.status, result.stderr).toBe(0);
      const since = Number(result.output.match(/^waiting-since=(\d+)\n$/)?.[1]);
      expect(since).toBeGreaterThanOrEqual(before);
      expect(since).toBeLessThanOrEqual(Date.now());
      expect(result.stdout).toContain("This run waits its turn: the check failed: ");
    });

    it("refuses a run without its own identity, an unknown mode and a wait without its start", () => {
      const identity = { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF_NAME: "1/merge" };
      expect(start(["check"], { GITHUB_EVENT_NAME: "pull_request" }).status).toBe(1);
      expect(start([], identity).status).toBe(1);
      expect(start(["other"], identity).status).toBe(1);
      for (const since of ["", "soon"]) expect(start(["wait"], { ...identity, WAITING_SINCE: since }).status).toBe(1);
    });
  });
});
