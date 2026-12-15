import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import {
  FRONT_LIMIT_MS,
  RELEASE_BUILD_JOB,
  RELEASE_SUPPLY_JOB,
  STALL_LIMIT_MS,
  TURN_JOB_NAME,
} from "./lib/hosted-macos-line.mjs";
import {
  API_RESERVE,
  isMainOrReleaseWork,
  isSwitchedOff,
  isUrgent,
  LINE_LIMIT,
  lineFor,
  LINES,
  readState,
  RECHECK_MS,
  SWITCH_LABEL,
  turnSummary,
  turnWarning,
  URGENT_LABEL,
  waitForTurn,
  workflowPath,
} from "./hosted-macos-turn.mjs";

const repository = "hebbianai/dure";
const MINUTE = 60_000;
const NOW = Date.parse("2026-12-12T19:00:00Z");
const PUBLIC_WORKFLOW = ".github/workflows/public-repository.yml";
const at = (minutes) => new Date(NOW + minutes * MINUTE).toISOString();

const run = (id, overrides = {}) => ({
  id,
  name: "Public repository",
  path: PUBLIC_WORKFLOW,
  event: "push",
  head_branch: "main",
  status: "in_progress",
  created_at: at(-30),
  html_url: `https://github.com/${repository}/actions/runs/${id}`,
  ...overrides,
});
const release = (id, overrides = {}) =>
  run(id, { name: "Release", path: ".github/workflows/release.yml", event: "workflow_dispatch", ...overrides });
const pullRequest = (id, overrides = {}) => run(id, { event: "pull_request", head_branch: `agent/${id}`, status: "queued", ...overrides });
// The branch GitHub makes for one merge queue entry: the pull request and the
// commit it was put on top of.
const queueBranch = (number) => `gh-readonly-queue/main/pr-${number}-${"b".repeat(40)}`;
const queued = (id, overrides = {}) => run(id, { event: "merge_group", head_branch: queueBranch(id), status: "queued", ...overrides });
const mac = (status, overrides = {}) => ({
  name: `Desktop checks ${status}`,
  labels: ["macos-15"],
  status,
  conclusion: null,
  runner_name: status === "queued" ? "" : "GitHub Actions 1000000001",
  created_at: at(-10),
  started_at: at(-5),
  ...overrides,
});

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

function fakeGitHub({ remaining = 1000, dispatches = [], pushes = [], groups = [], waiting = [], inLine = 0, jobs = {}, issues = {}, off = false } = {}) {
  const state = { remaining, dispatches, pushes, groups, waiting, inLine, jobs, issues, off, fail: null };
  const requested = [];
  const listing = (query) => `repos/${repository}/actions/runs?${query}&exclude_pull_requests=true`;
  const api = (route) => {
    requested.push(route.replace(`repos/${repository}/`, ""));
    if (state.fail) throw state.fail;
    if (route === "rate_limit") return { resources: { core: { remaining: state.remaining } } };
    if (route === `repos/${repository}/labels/${encodeURIComponent(SWITCH_LABEL)}`) {
      if (state.off instanceof Error) throw state.off;
      if (state.off) return { name: SWITCH_LABEL };
      throw Object.assign(new Error("Command failed: gh api"), { stderr: "gh: Not Found (HTTP 404)\n" });
    }
    if (route === listing("event=workflow_dispatch&per_page=50")) return { workflow_runs: state.dispatches };
    if (route === listing("event=push&per_page=50")) return { workflow_runs: state.pushes };
    if (route === listing("event=merge_group&per_page=50")) return { workflow_runs: state.groups };
    if (route === listing("status=queued&per_page=100")) return { workflow_runs: state.waiting };
    if (route === `repos/${repository}/actions/runs?status=pending&per_page=1`) return { total_count: state.inLine, workflow_runs: [] };
    const issue = route.match(/^repos\/hebbianai\/dure\/issues\/(\d+)$/)?.[1];
    if (issue && state.issues[issue]) return state.issues[issue];
    const id = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
    if (id && state.jobs[id]) return { total_count: state.jobs[id].length, jobs: state.jobs[id] };
    throw new Error(`unexpected route ${route}`);
  };
  return { api, state, requested };
}
const labelled = (...names) => ({ state: "open", labels: names.map((name) => ({ name })) });
const read = (github, overrides = {}) =>
  readState({ api: github.api, repository, workflow: PUBLIC_WORKFLOW, pullRequest: "7", runId: "700", ...overrides });

describe("reading what GitHub knows", () => {
  const building = [mac("in_progress", { name: "build" }), mac("in_progress", { name: "linux-packages / Hmux for Linux" })];

  it("decides from a release alone while that still has to get its runners", () => {
    for (const status of ["pending", "requested", "queued", "waiting", "in_progress"]) {
      const github = fakeGitHub({ dispatches: [release(1, { status: "completed" }), release(2, { status })], jobs: { 2: [] } });
      expect(read(github), status).toEqual({ release: { run: github.state.dispatches[1], jobs: [] } });
      expect(github.requested).toHaveLength(3);
    }
  });

  it("reads the rest as well once the release has them, or only the release while the rule is off", () => {
    const github = fakeGitHub({ dispatches: [release(2)], groups: [queued(6)], jobs: { 2: building, 6: [] }, issues: { 7: labelled() } });
    const state = read(github);
    expect(state.release).toEqual({ run: release(2), jobs: building });
    // The release is not one of main's runs: it would hold the line as such.
    expect(state.main.map((entry) => entry.run.id)).toEqual([6]);
    github.requested.length = 0;
    expect(read(github, { switchedOff: true })).toEqual({ release: { run: release(2), jobs: [] } });
    expect(github.requested.filter((path) => path.includes("/jobs"))).toEqual([]);
    github.state.issues[7] = labelled(URGENT_LABEL);
    expect(read(github)).toEqual({ release: state.release, urgent: true });
  });

  it("doesn't wait for a release that stands behind another", () => {
    const behind = release(3, { status: "pending" });
    const github = fakeGitHub({ dispatches: [behind, release(2)], jobs: { 2: building, 3: [] }, issues: { 7: labelled() } });
    expect(read(github).release.run.id).toBe(2);
    expect(read(github).main).toEqual([]);
    const first = fakeGitHub({ dispatches: [behind], jobs: { 3: [] } });
    expect(read(first)).toEqual({ release: { run: behind, jobs: [] } });
  });

  it("reads the label of an open pull request before anything that only others wait for", () => {
    const github = fakeGitHub({ issues: { 7: labelled("bug", URGENT_LABEL) } });
    expect(read(github)).toEqual({ release: null, urgent: true });
    expect(github.requested).toEqual(["rate_limit", expect.stringContaining("workflow_dispatch"), "issues/7"]);
  });

  it("finds main's, the queue's and the tag's unfinished runs, and the others that wait for a runner", () => {
    const github = fakeGitHub({
      dispatches: [
        run(1, { event: "workflow_dispatch", head_branch: "v0.2.84" }),
        run(2, { event: "workflow_dispatch", head_branch: "dependabot/cargo/hmux" }),
      ],
      pushes: [run(3, { status: "pending", created_at: at(-3) }), run(4), run(5, { status: "completed" })],
      groups: [queued(6), queued(8, { status: "completed" })],
      waiting: [queued(6), pullRequest(9), pullRequest(700), run(2, { event: "workflow_dispatch", head_branch: "dependabot/cargo/hmux" })],
      jobs: { 1: [mac("in_progress")], 2: [], 4: [], 6: [mac("queued")], 9: [mac("queued")] },
      issues: { 7: labelled() },
    });
    const state = read(github);
    // A push run still behind its concurrency group (3) has no job to wait for.
    expect(state.main.map((entry) => entry.run.id)).toEqual([1, 4, 6]);
    // Not the run that asks (700), and not the queue's again.
    expect(state.ahead.map((entry) => entry.run.id)).toEqual([9, 2]);
    expect(state.ahead[0].jobs).toEqual([mac("queued")]);
    expect(state).toMatchObject({ release: null, urgent: false, movedAt: NOW - 3 * MINUTE });
  });

  it("asks for the jobs of runs that wait for a runner, and nothing about the ones in the line", () => {
    const github = fakeGitHub({ groups: [queued(6)], waiting: [pullRequest(9)], jobs: { 6: [], 9: [] }, issues: { 7: labelled() } });
    read(github);
    // rate_limit (free), four listings, the labels, and the jobs of runs 6 and 9.
    // Runs in the line are "pending", so their number changes nothing here.
    expect(github.requested).toHaveLength(8);
    expect(github.requested.filter((route) => route.includes("status="))).toEqual([
      "actions/runs?status=queued&per_page=100&exclude_pull_requests=true",
    ]);
  });

  it("refuses an incomplete answer and leaves the last requests to main and release runs", () => {
    const broken = fakeGitHub();
    broken.state.pushes = undefined;
    broken.state.issues = { 7: labelled() };
    expect(() => read(broken)).toThrow(/event=push.*incomplete/);
    const low = fakeGitHub({ remaining: API_RESERVE - 1, dispatches: [release(3)] });
    expect(() => read(low)).toThrow(`only ${API_RESERVE - 1} API requests remain this hour`);
    expect(low.requested).toEqual(["rate_limit"]);
  });
});

describe("the switch", () => {
  const switchOf = (off) => isSwitchedOff({ api: fakeGitHub({ off }).api, repository });

  it("is off while the label exists in the repository, in any letter case", () => {
    expect(switchOf(false)).toBe(false);
    expect(switchOf(true)).toBe(true);
    expect(isSwitchedOff({ api: () => ({ name: "CI: macOS line off" }), repository })).toBe(true);
  });

  it("is not taken for on or off when GitHub gives no answer", () => {
    expect(() => switchOf(new Error("HTTP 502"))).toThrow("HTTP 502");
  });

  it("leaves only main, the queue and a release to ask for", () => {
    const github = fakeGitHub({ pushes: [run(4)], jobs: { 4: [mac("queued")] }, waiting: [pullRequest(9)] });
    const state = read(github, { switchedOff: true });
    expect(state).toEqual({ release: null, main: [{ run: run(4), jobs: [mac("queued")] }] });
    // Not the pull request's labels, nor the runs before: reading those can fail.
    expect(github.requested.filter((route) => /issues|status=queued/.test(route))).toEqual([]);
  });

  it("is described where maintainers look for it", () => {
    const text = readFileSync(new URL("../docs/maintainers/ci-switches.md", import.meta.url), "utf8");
    expect(text).toContain(`gh label create "${SWITCH_LABEL}" --repo ${repository}`);
    expect(text).toContain(`gh label delete "${SWITCH_LABEL}" --repo ${repository}`);
    expect(text).toContain("gh workflow disable merge-queue-cleanup.yml");
    expect(existsSync(new URL("../.github/workflows/merge-queue-cleanup.yml", import.meta.url))).toBe(true);
    // GitHub refuses a longer description.
    expect(text.match(/--description "([^"]+)"/)[1].length).toBeLessThanOrEqual(100);
  });
});

describe("the urgent label", () => {
  const urgent = (issue, overrides = {}) =>
    isUrgent({ api: fakeGitHub({ issues: { 7: issue } }).api, repository, workflow: PUBLIC_WORKFLOW, pullRequest: "7", ...overrides });

  it("counts while the pull request is open, for the checks a merge needs", () => {
    expect(urgent(labelled(URGENT_LABEL))).toBe(true);
    expect(urgent(labelled("urgent", "ci"))).toBe(false);
    expect(urgent({ ...labelled(URGENT_LABEL), state: "closed" })).toBe(false);
    // Not the same pull request's Windows installer, and no run without one.
    expect(urgent(labelled(URGENT_LABEL), { workflow: ".github/workflows/windows-desktop.yml" })).toBe(false);
    expect(urgent(labelled(URGENT_LABEL), { pullRequest: null })).toBe(false);
  });
});

describe("the line a run joins", () => {
  const join = (github) => lineFor({ api: github.api, repository, workflow: PUBLIC_WORKFLOW, pullRequest: "7" });

  it("is the urgent one with the label, however long the other is", () => {
    const github = fakeGitHub({ inLine: 500, issues: { 7: labelled(URGENT_LABEL) } });
    expect(join(github)).toBe(LINES.urgent);
    expect(github.requested).toEqual(["issues/7"]);
  });

  it("is a second one before the first is full, because GitHub cancels the 101st run that waits", () => {
    const github = fakeGitHub({ inLine: LINE_LIMIT - 1, issues: { 7: labelled() } });
    expect(join(github)).toBe(LINES.ordinary);
    github.state.inLine = LINE_LIMIT;
    expect(join(github)).toBe(LINES.overflow);
    expect(LINE_LIMIT).toBeLessThan(100);
  });
});

describe("waiting at the front of the line", () => {
  const free = { release: null, urgent: false, main: [], movedAt: NOW, ahead: [] };
  const held = { ...free, main: [{ run: queued(6), jobs: [mac("queued")] }] };

  // Waits with one state per look (the last one repeats); an Error is a look that
  // failed. The run asked an hour before it came to the front.
  async function wait(looks, asked = 60) {
    const clock = { now: NOW, sleeps: 0, logs: [] };
    const look = () => looks[Math.min(clock.sleeps, looks.length - 1)];
    const result = await waitForTurn({
      readSwitch: () => look().switchedOff ?? false,
      read: (switchedOff) => {
        expect(switchedOff).toBe(look().switchedOff ?? false);
        if (look() instanceof Error) throw look();
        return { ...look(), movedAt: look().stuckSince ?? clock.now };
      },
      askedAt: NOW - asked * MINUTE,
      now: () => clock.now,
      log: (line) => clock.logs.push(line),
      sleep: async (milliseconds) => {
        clock.now += milliseconds;
        clock.sleeps += 1;
      },
    });
    return { result, ...clock };
  }

  it("starts at once when nothing waits for a runner", async () => {
    const { result, sleeps } = await wait([free]);
    expect(result).toEqual({ because: "turn", waitedMs: 60 * MINUTE, heldBy: [] });
    expect(sleeps).toBe(0);
    expect(turnWarning(result)).toBeNull();
    expect(turnSummary(result)).toBe("### Hosted macOS turn\n\nThe turn came 1h 00m after this run asked for it.\n");
  });

  it("looks again every two minutes and names whom it waited for", async () => {
    const { result, logs } = await wait([{ release: { run: release(10), jobs: [] } }, held, free]);
    expect(RECHECK_MS).toBe(2 * MINUTE);
    expect(result).toMatchObject({ because: "turn", waitedMs: 64 * MINUTE });
    expect(logs).toEqual([
      "Release run 10 (workflow_dispatch on main) has not queued its builds yet; checking again in 2m 00s.",
      `Public repository run 6 (merge_group on ${queueBranch(6)}) has hosted macOS jobs waiting for a runner; checking again in 2m 00s.`,
    ]);
    expect(turnSummary(result)).toBe(
      [
        "### Hosted macOS turn",
        "",
        "The turn came 1h 04m after this run asked for it.",
        "",
        "At the front of the line it waited for:",
        "",
        `- Release run [10](https://github.com/${repository}/actions/runs/10) (workflow_dispatch on \`main\`) has not queued its builds yet`,
        `- Public repository run [6](https://github.com/${repository}/actions/runs/6) (merge_group on \`${queueBranch(6)}\`) has hosted macOS jobs waiting for a runner`,
        "",
      ].join("\n"),
    );
  });

  it("starts as soon as the pull request gets the urgent label", async () => {
    const { result } = await wait([held, { release: null, urgent: true }]);
    expect(result).toMatchObject({ because: "urgent", waitedMs: 62 * MINUTE });
    expect(turnSummary(result)).toContain(`labelled \`${URGENT_LABEL}\``);
    expect(turnWarning(result)).toBeNull();
  });

  it("lets the runs of the line go when the rule is switched off while they wait", async () => {
    // This one asked an hour ago, so 30 minutes of the old rule are left.
    const off = { switchedOff: true, release: null, main: held.main };
    const { result } = await wait([held, off]);
    expect(result).toMatchObject({ because: "switched off", waitedMs: 90 * MINUTE });
    expect(turnSummary(result)).toContain(`\`${SWITCH_LABEL}\``);
  });

  it("keeps waiting for a queue that moves, until GitHub would end the job", async () => {
    const { result } = await wait([held]);
    expect(result).toMatchObject({ because: "front", waitedMs: 60 * MINUTE + FRONT_LIMIT_MS });
    expect(turnWarning(result)).toContain("Its hosted macOS jobs start now.");
  });

  it("starts with a warning when the queue stands still", async () => {
    const { result } = await wait([{ ...held, stuckSince: NOW }]);
    expect(result).toMatchObject({ because: "stalled", waitedMs: 60 * MINUTE + STALL_LIMIT_MS });
    expect(turnSummary(result)).toContain("neither main nor its merge queue has moved");
  });

  it("waits on while GitHub can't be read, and starts after the limit instead of failing", async () => {
    const down = new Error("HTTP 502");
    const { result, logs } = await wait([down]);
    expect(result).toMatchObject({ because: "unreadable", waitedMs: STALL_LIMIT_MS, heldBy: [] });
    expect(logs[0]).toBe("The check failed: HTTP 502; checking again in 2m 00s.");
    // One that waited longer than that still gives GitHub ten minutes to answer.
    expect((await wait([down], 300)).result.waitedMs).toBe(310 * MINUTE);
    const recovered = await wait([...Array(4).fill(down), held, ...Array(4).fill(down), free], 300);
    expect(recovered.result).toMatchObject({ because: "turn", waitedMs: 300 * MINUTE + 9 * RECHECK_MS });
  });

  it("lets the line go at once when it is switched off while GitHub answers only in part", async () => {
    // The switch was read, and then a listing failed.
    const partly = Object.assign(new Error("HTTP 502"), { switchedOff: true });
    for (const asked of [100, 10]) {
      expect((await wait([partly], asked)).result).toMatchObject({ because: "unreadable", waitedMs: asked * MINUTE });
    }
  });

  it("never fails the checks, also when a state makes no sense", async () => {
    expect((await wait([{ release: null }], 85)).result).toMatchObject({ because: "unreadable", waitedMs: 95 * MINUTE });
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
      expect(job.permissions).toEqual({ actions: "read", contents: "read", "pull-requests": "read" });
      for (const step of job.steps) {
        expect(step.if, step.name ?? step.uses).toBeUndefined();
        if (step.uses) expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
      }
      expect(job.steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
      expect(job.steps.at(-1).run).toBe(`node scripts/hosted-macos-turn.mjs ${mode}`);
      expect(job.steps.at(-1).env.GH_TOKEN).toBe("${{ github.token }}");
      expect(job.steps.at(-1).env.PULL_REQUEST).toBe("${{ github.event.pull_request.number }}");
    }
  });

  it("lets one run wait on a runner while the others queue behind it, oldest first", () => {
    // Each waiting job used to hold one of the jobs the account may run at once:
    // 13 of them during the v0.2.97 release, whose own build found no free place
    // with one macOS job running (#1379).
    const { check, wait } = workflows["hosted-macos-turn.yml"].jobs;
    expect(check.concurrency).toBeUndefined();
    expect(check.outputs).toEqual({
      line: "${{ steps.turn.outputs.line }}",
      "asked-at": "${{ steps.turn.outputs.asked-at }}",
    });
    expect(check.steps.at(-1).id).toBe("turn");
    expect(wait.needs).toBe("check");
    expect(wait.if).toBe("needs.check.outputs.line != ''");
    // One line for every workflow, so one run at a time gets its turn. Without
    // `queue: max` a third run would cancel the second.
    expect(wait.concurrency).toEqual({ group: "hosted-macos-${{ needs.check.outputs.line }}", queue: "max" });
    expect(new Set(Object.values(LINES)).size).toBe(3);
    expect(wait.steps.at(-1).env.ASKED_AT).toBe("${{ needs.check.outputs.asked-at }}");
    // GitHub ends any job on a hosted runner after six hours.
    expect(wait["timeout-minutes"] * MINUTE).toBeGreaterThan(FRONT_LIMIT_MS + RECHECK_MS);
    expect(wait["timeout-minutes"]).toBeLessThanOrEqual(360);
  });

  it("makes every hosted macOS job outside the release wait its turn", () => {
    const gated = [];
    const expectTurn = ({ file, workflow, name, job }) => {
      const turns = turnsOf(workflow, job);
      expect(turns, `${file} ${name}`).toHaveLength(1);
      const permissions = { actions: "read", contents: "read", "pull-requests": "read" };
      expect(workflow.jobs[turns[0]].permissions, file).toEqual(permissions);
      // A caller of the calling workflow has to grant them as well.
      for (const caller of callersOf(file)) expect(caller.job.permissions, caller.name).toEqual(permissions);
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
      "control-plane-macos-artifact.yml build",
      "linux-desktop.yml packages",
      "macos-provisioning-check.yml check",
      "public-repository.yml desktop",
      "public-repository.yml hmux",
      "public-repository.yml mobile-rust",
      "public-repository.yml shared-protocol",
      "release-build-rehearsal-build.yml build",
      "release-launch-check.yml launch",
      "windows-desktop.yml supply",
    ]);
  });

  it("finds a skipped turn under the name the public checks give it", () => {
    const turns = Object.values(workflows["public-repository.yml"].jobs).filter((job) => job.uses === TURN);
    expect(turns.map((job) => job.name)).toEqual([TURN_JOB_NAME]);
  });

  it("gives the release no hosted macOS job after the build and the Linux supply", () => {
    // Others stop yielding to a release once those two have runners. Every job has
    // to be one of the kinds below, so a new way to pick a runner fails here.
    const { jobs } = workflows["release.yml"];
    const before = (name, seen = new Set()) => {
      for (const need of [jobs[name].needs ?? []].flat()) if (!seen.has(need)) before(need, seen.add(need));
      return seen;
    };
    const build = jobs[RELEASE_BUILD_JOB];
    const supply = jobs[RELEASE_SUPPLY_JOB];
    const macosRunner = "${{ fromJSON(needs.source.outputs.macos_runner) }}";
    expect(build["runs-on"]).toBe(macosRunner);
    expect(supply.uses).toBe("./.github/workflows/linux-desktop-build.yml");
    // GitHub lists them under these names, and queues them together: neither waits
    // for the other.
    expect([build.name, supply.name]).toEqual([undefined, undefined]);
    expect(before(RELEASE_BUILD_JOB).has(RELEASE_SUPPLY_JOB)).toBe(false);
    expect(before(RELEASE_SUPPLY_JOB).has(RELEASE_BUILD_JOB)).toBe(false);
    for (const [name, job] of Object.entries(jobs)) {
      if (name === RELEASE_BUILD_JOB || name === RELEASE_SUPPLY_JOB || job["runs-on"] === "ubuntu-24.04") continue;
      if (job["runs-on"] === macosRunner && before(RELEASE_BUILD_JOB).has(name)) continue;
      // After the build only on the maintainers' own machine, and Linux signing,
      // which a hosted release does on Linux.
      const allowed = {
        "release-host": [macosRunner, "always() && needs.source.result == 'success' && inputs.macos_runner != 'github-hosted'"],
        "linux-sign": ["${{ fromJSON(needs.source.outputs.linux_signing_runner) }}", job.if],
        // An entitled build's launch check (#1441), which the draft waits for.
        // Its jobs, once queued, are the release's hosted macOS jobs waiting
        // for a runner, so the release has the line again until they start.
        launch: [undefined, "always() && !cancelled() && needs.build.result == 'success' && needs.build.outputs.entitled == 'true'"],
      };
      expect([job["runs-on"], job.if], name).toEqual(allowed[name]);
    }
    const runner = jobs.source.steps.find((step) => step.id === "runner").run;
    expect(runner).toMatch(/github-hosted\) labels='"macos-15"' linux_signing='"ubuntu-24\.04"' ;;/);
    expect(jobs.source.outputs).toMatchObject({
      macos_runner: "${{ steps.runner.outputs.labels }}",
      linux_signing_runner: "${{ steps.runner.outputs.linux_signing_labels }}",
    });

    // The supply's one hosted macOS job comes first in the workflow it calls.
    const { supply: hosted, package: packages, ...others } = workflows["linux-desktop-build.yml"].jobs;
    expect(others).toEqual({});
    expect([hosted["runs-on"], hosted.needs]).toEqual(["macos-15", undefined]);
    expect(packages["runs-on"]).toBe("${{ matrix.runner }}");
    for (const { runner: label } of packages.strategy.matrix.include) expect(label).toMatch(/^ubuntu-/);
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
          // A wait that should have ended would look again for an hour and a half.
          timeout: 10_000,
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

    it("sends other work to the line with the time it asked, also when its labels are unreadable", () => {
      // The rehearsal on main is not main or release work.
      const before = Date.now();
      const rehearsal = { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF_NAME: "main", GITHUB_WORKFLOW_REF: caller("release-build-rehearsal.yml") };
      const request = { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF_NAME: "7/merge", GITHUB_WORKFLOW_REF: caller("public-repository.yml"), PULL_REQUEST: "7" };
      for (const environment of [rehearsal, request]) {
        const result = start(["check"], environment);
        expect(result.status, result.stderr).toBe(0);
        const since = Number(result.output.match(/^line=line\nasked-at=(\d+)\n$/)?.[1]);
        expect(since).toBeGreaterThanOrEqual(before);
        expect(since).toBeLessThanOrEqual(Date.now());
        expect(result.stdout).toContain("This run joins the line for hosted macOS runners.");
        expect(result.stdout).toContain("GitHub is unreadable, so this run joins the ordinary line: ");
      }
    });

    it("reads the pull request's label when it joins a line, and again at its front", () => {
      const directory = mkdtempSync(join(tmpdir(), "dure-macos-turn-gh-"));
      const issue = `repos/${repository}/issues/7`;
      writeFileSync(
        join(directory, "gh"),
        `#!${process.execPath}\nconst route = process.argv[3];\n` +
          `const { SWITCH } = process.env;\n` +
          // As gh reports a label that does not exist.
          `if (route.includes("/labels/") && !SWITCH) { console.error("gh: Not Found (HTTP 404)"); process.exit(1); }\n` +
          `if (SWITCH && !route.includes("/labels/")) { console.error("gh: Bad Gateway (HTTP 502)"); process.exit(1); }\n` +
          `const answer = route === "rate_limit" ? { resources: { core: { remaining: 1000 } } }\n` +
          `  : route.includes("/labels/") ? { name: SWITCH }\n` +
          `  : route === ${JSON.stringify(issue)} ? { state: "open", labels: [{ name: ${JSON.stringify(URGENT_LABEL)} }] }\n` +
          `  : route.includes("event=workflow_dispatch") ? { workflow_runs: [] } : null;\n` +
          `if (!answer) process.exit(1);\nconsole.log(JSON.stringify(answer));\n`,
        { mode: 0o755 },
      );
      try {
        const environment = {
          PATH: directory,
          GITHUB_EVENT_NAME: "pull_request",
          GITHUB_REF_NAME: "7/merge",
          GITHUB_WORKFLOW_REF: caller("public-repository.yml"),
          PULL_REQUEST: "7",
        };
        expect(start(["check"], environment).output).toMatch(/^line=urgent\nasked-at=\d+\n$/);
        const waited = start(["wait"], { ...environment, ASKED_AT: String(Date.now()) });
        expect(waited.status, waited.stderr).toBe(0);
        expect(waited.stdout).toContain(`labelled \`${URGENT_LABEL}\``);
        // Switched off while nothing but the label can be read.
        const released = start(["wait"], { ...environment, SWITCH: SWITCH_LABEL, ASKED_AT: String(Date.now() - 20 * MINUTE) });
        expect(released.status, released.stderr).toBe(0);
        expect(released.stdout).toContain("::warning::Stopped waiting: GitHub could not be read");
      } finally {
        rmSync(directory, { recursive: true, force: true });
      }
    });

    it("refuses a run without its own identity, an unknown mode and a wait without its start", () => {
      const identity = { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF_NAME: "1/merge" };
      expect(start(["check"], { GITHUB_EVENT_NAME: "pull_request" }).status).toBe(1);
      expect(start([], identity).status).toBe(1);
      expect(start(["other"], identity).status).toBe(1);
      for (const since of ["", "soon"]) expect(start(["wait"], { ...identity, ASKED_AT: since }).status).toBe(1);
    });
  });
});
