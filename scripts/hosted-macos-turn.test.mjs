import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import {
  decideQueueTurn,
  FRONT_LIMIT_MS,
  GIVE_WAY_AFTER_MS,
  RELEASE_BUILD_JOBS,
  RELEASE_FIRST_LIMIT_MS,
  STALL_LIMIT_MS,
  TURN_JOB_NAME,
} from "./lib/hosted-macos-line.mjs";
import {
  AFTER_MERGE_LINE_PREFIX,
  API_RESERVE,
  isMainOrReleaseWork,
  isSwitchedOff,
  LINE_LIMIT,
  lineFor,
  LINES,
  QUEUE_LINE_PREFIX,
  readRelease,
  readState,
  RECHECK_MS,
  SWITCH_LABEL,
  turnSummary,
  turnWarning,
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

  it("leaves everything else to wait its turn, manual builds on main too", () => {
    expect(work("pull_request", PUBLIC, "1108/merge")).toBe(false);
    // The checks the Dependabot jobs start on a Dependabot branch are pull request work.
    expect(work("workflow_dispatch", PUBLIC, "dependabot/cargo/hmux/cargo-3b7c4cc83d")).toBe(false);
    expect(work("workflow_dispatch", PUBLIC, "agent/roadmap-836")).toBe(false);
    expect(work("workflow_dispatch", PUBLIC, "v0.2")).toBe(false);
    expect(work("workflow_dispatch", RELEASE, "agent/roadmap-836")).toBe(false);
    expect(work("workflow_dispatch", ".github/workflows/control-plane-macos-artifact.yml", "main")).toBe(false);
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

function fakeGitHub({ remaining = 1000, dispatches = [], pushes = [], groups = [], waiting = [], inLine = 0, jobs = {}, off = false } = {}) {
  const state = { remaining, dispatches, pushes, groups, waiting, inLine, jobs, off, fail: null };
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
    const id = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
    if (id && state.jobs[id]) return { total_count: state.jobs[id].length, jobs: state.jobs[id] };
    throw new Error(`unexpected route ${route}`);
  };
  return { api, state, requested };
}
const read = (github, overrides = {}) => readState({ api: github.api, repository, runId: "700", ...overrides });

describe("reading what GitHub knows", () => {
  const building = [
    mac("in_progress", { name: "macos-hmux" }),
    mac("in_progress", { name: "macos-backend" }),
    mac("in_progress", { name: "build" }),
    mac("in_progress", { name: "linux-packages / Hmux for Linux" }),
  ];

  it("decides from a release alone while that still has to get its runners", () => {
    for (const status of ["pending", "requested", "queued", "waiting", "in_progress"]) {
      const github = fakeGitHub({ dispatches: [release(1, { status: "completed" }), release(2, { status })], jobs: { 2: [] } });
      expect(read(github), status).toEqual({ release: { run: github.state.dispatches[1], jobs: [] } });
      expect(github.requested).toHaveLength(3);
    }
  });

  it("reads the rest as well once the release has them, or only the release while the rule is off", () => {
    const github = fakeGitHub({ dispatches: [release(2)], groups: [queued(6)], jobs: { 2: building, 6: [] } });
    const state = read(github);
    expect(state.release).toEqual({ run: release(2), jobs: building });
    // The release is not one of main's runs: it would hold the line as such.
    expect(state.main.map((entry) => entry.run.id)).toEqual([6]);
    github.requested.length = 0;
    expect(read(github, { switchedOff: true })).toEqual({ release: { run: release(2), jobs: [] } });
    expect(github.requested.filter((path) => path.includes("/jobs"))).toEqual([]);
  });

  it("doesn't wait for a release that stands behind another", () => {
    const behind = release(3, { status: "pending" });
    const github = fakeGitHub({ dispatches: [behind, release(2)], jobs: { 2: building, 3: [] } });
    expect(read(github).release.run.id).toBe(2);
    expect(read(github).main).toEqual([]);
    const first = fakeGitHub({ dispatches: [behind], jobs: { 3: [] } });
    expect(read(first)).toEqual({ release: { run: behind, jobs: [] } });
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
    });
    const state = read(github);
    // A push run still behind its concurrency group (3) has no job to wait for.
    expect(state.main.map((entry) => entry.run.id)).toEqual([1, 4, 6]);
    // Not the run that asks (700), and not the queue's again.
    expect(state.ahead.map((entry) => entry.run.id)).toEqual([9, 2]);
    expect(state.ahead[0].jobs).toEqual([mac("queued")]);
    expect(state).toMatchObject({ release: null, movedAt: NOW - 3 * MINUTE });
  });

  it("asks for the jobs of runs that wait for a runner, and nothing about the ones in the line", () => {
    const github = fakeGitHub({ groups: [queued(6)], waiting: [pullRequest(9)], jobs: { 6: [], 9: [] } });
    read(github);
    // rate_limit (free), four listings and the jobs of runs 6 and 9. Runs in the
    // line are "pending", so their number changes nothing here.
    expect(github.requested).toHaveLength(7);
    expect(github.requested.filter((route) => route.includes("status="))).toEqual([
      "actions/runs?status=queued&per_page=100&exclude_pull_requests=true",
    ]);
  });

  it("refuses an incomplete answer and leaves the last requests to main and release runs", () => {
    const broken = fakeGitHub();
    broken.state.pushes = undefined;
    expect(() => read(broken)).toThrow(/event=push.*incomplete/);
    const low = fakeGitHub({ remaining: API_RESERVE - 1, dispatches: [release(3)] });
    expect(() => read(low)).toThrow(`only ${API_RESERVE - 1} API requests remain this hour`);
    expect(low.requested).toEqual(["rate_limit"]);
  });
});

describe("a merge queue entry and the release", () => {
  const building = [
    mac("in_progress", { name: "macos-hmux" }),
    mac("in_progress", { name: "macos-backend" }),
    mac("in_progress", { name: "build" }),
    mac("in_progress", { name: "linux-packages / Hmux for Linux" }),
  ];
  const decide = (release, waited = 5, extra = {}) =>
    decideQueueTurn({ now: NOW, askedAt: NOW - waited * MINUTE, switchedOff: false, release, ...extra });

  const linux = (name, status = "in_progress") => ({ name, labels: ["ubuntu-24.04"], status, conclusion: null, runner_name: "GitHub Actions 7" });
  const verified = mac("completed", { name: "verification", conclusion: "success" });

  it("lets a release go first while one of its hosted macOS jobs waits, or just before it queues its builds", () => {
    const waiting = { run: release(2), jobs: [...building, mac("queued", { name: "launch / macOS 11" })] };
    expect(decide(waiting)).toEqual({ start: false, run: release(2), reason: "has hosted macOS jobs waiting for a runner" });
    const parallelWaiting = {
      run: release(2),
      jobs: [mac("in_progress", { name: "macos-hmux" }), mac("queued", { name: "macos-backend" }), mac("in_progress", { name: "build" })],
    };
    expect(decide(parallelWaiting)).toEqual({ start: false, run: release(2), reason: "has hosted macOS jobs waiting for a runner" });
    for (const jobs of [[], [linux("source")], [verified, linux("version")]]) {
      expect(decide({ run: release(2), jobs }), JSON.stringify(jobs)).toEqual({
        start: false,
        run: release(2),
        reason: "is about to queue its builds",
      });
    }
  });

  it("doesn't hold back while the release needs no runner: a Mac of its own, an approval, or its builds running", () => {
    // A full verification holds its Mac for hours; waiting would free no runner for the build.
    expect(decide({ run: release(2), jobs: [linux("source", "completed"), mac("in_progress", { name: "verification" })] })).toEqual({
      start: true,
      because: "turn",
    });
    // A build that waits for a person's approval is listed without its labels,
    // while macos-hmux and macos-backend already have their runners.
    const approval = { name: "build", labels: [], status: "waiting", conclusion: null, runner_name: "" };
    expect(decide({
      run: release(2),
      jobs: [verified, mac("in_progress", { name: "macos-hmux" }), mac("in_progress", { name: "macos-backend" }), approval],
    }).start).toBe(true);
    // While a parallel macOS build job is still queued, the queue holds back even if build awaits approval.
    expect(decide({
      run: release(2),
      jobs: [verified, mac("queued", { name: "macos-hmux" }), mac("in_progress", { name: "macos-backend" }), approval],
    })).toEqual({ start: false, run: release(2), reason: "has hosted macOS jobs waiting for a runner" });
    expect(decide({ run: release(2), jobs: building })).toEqual({ start: true, because: "turn" });
    expect(decide(null)).toEqual({ start: true, because: "turn" });
  });

  it("starts after the longest time allowed, at once when GitHub can't be read, and while the line is switched off", () => {
    expect(RELEASE_FIRST_LIMIT_MS).toBe(30 * MINUTE);
    const asking = { run: release(2), jobs: [] };
    expect(decide(asking, 29).start).toBe(false);
    expect(decide(asking, 30)).toEqual({ start: true, because: "release" });
    expect(decide(asking, 0, { problem: "HTTP 502" })).toEqual({ start: true, because: "unread" });
    expect(decide(asking, 0, { switchedOff: true })).toEqual({ start: true, because: "switched off" });
  });

  it("reads only the release and its jobs", () => {
    const github = fakeGitHub({ dispatches: [release(2)], groups: [queued(6)], waiting: [pullRequest(9)], jobs: { 2: building } });
    expect(readRelease({ api: github.api, repository })).toEqual({ release: { run: release(2), jobs: building } });
    expect(github.requested).toEqual([
      "rate_limit",
      "actions/runs?event=workflow_dispatch&per_page=50&exclude_pull_requests=true",
      "actions/runs/2/jobs?filter=latest&per_page=100&page=1",
    ]);
    expect(readRelease({ api: fakeGitHub().api, repository })).toEqual({ release: null });
    expect(() => readRelease({ api: fakeGitHub({ remaining: API_RESERVE - 1 }).api, repository })).toThrow("API requests remain");
  });

  it("waits with the same loop as the line, and says why it stopped", async () => {
    const clock = { now: NOW, logs: [] };
    const looks = [{ release: { run: release(2), jobs: [mac("queued", { name: "build" })] } }, { release: { run: release(2), jobs: building } }];
    const result = await waitForTurn({
      readSwitch: () => false,
      read: () => looks[Math.min(clock.logs.length, looks.length - 1)],
      decide: decideQueueTurn,
      askedAt: NOW,
      now: () => clock.now,
      log: (line) => clock.logs.push(line),
      sleep: async (milliseconds) => {
        clock.now += milliseconds;
      },
    });
    expect(result).toEqual({ because: "turn", waitedMs: 2 * MINUTE, heldBy: [{ start: false, run: release(2), reason: "has hosted macOS jobs waiting for a runner" }] });
    expect(clock.logs).toEqual(["Release run 2 (workflow_dispatch on main) has hosted macOS jobs waiting for a runner; checking again in 2m 00s."]);
    expect(turnWarning({ because: "release" })).toBe(
      "Stopped letting the release go first: it has had the longest time allowed. Its hosted macOS jobs start now.",
    );
    expect(turnWarning({ because: "unread" })).toBe("Did not wait for the release: GitHub could not be read. Its hosted macOS jobs start now.");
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
    // Not the runs before: reading those can fail.
    expect(github.requested.filter((route) => route.includes("status=queued"))).toEqual([]);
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

describe("the line a run joins", () => {
  const join = (github) => lineFor({ api: github.api, repository });

  it("is a second one before the first is full, because GitHub cancels the 101st run that waits", () => {
    const github = fakeGitHub({ inLine: LINE_LIMIT - 1 });
    expect(join(github)).toBe(LINES.ordinary);
    github.state.inLine = LINE_LIMIT;
    expect(join(github)).toBe(LINES.overflow);
    expect(LINE_LIMIT).toBeLessThan(100);
    // Only the number of runs that wait: no pull request's labels.
    expect(github.requested).toEqual(["actions/runs?status=pending&per_page=1", "actions/runs?status=pending&per_page=1"]);
  });
});

describe("waiting at the front of the line", () => {
  const free = { release: null, main: [], movedAt: NOW, ahead: [] };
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

  it("ends without a turn when a run after the merge stops, and says why", async () => {
    const clock = { now: NOW, sleeps: 0 };
    const looks = [null, null, { stop: "failed", jobs: ["After the merge / App core checks (tests)"] }];
    const result = await waitForTurn({
      readSwitch: () => false,
      read: () => held,
      stop: (now) => {
        expect(now).toBe(clock.now);
        return looks[clock.sleeps];
      },
      askedAt: NOW,
      now: () => clock.now,
      log: () => {},
      sleep: async (milliseconds) => {
        clock.now += milliseconds;
        clock.sleeps += 1;
      },
    });
    expect(result).toEqual({ stopped: looks[2], because: "failed", waitedMs: 4 * MINUTE, heldBy: [{ start: false, run: queued(6), reason: "has hosted macOS jobs waiting for a runner" }] });
    expect(turnWarning(result)).toBeNull();
    expect(turnSummary(result)).toBe(
      "### Hosted macOS turn\n\nAfter 4m 00s in line: Stopped waiting: this run's own checks did not pass (After the merge / App core checks (tests)). " +
        "Its hosted macOS jobs don't run, so its result and its report come now; the next run after the merge checks the same commits. " +
        "To check this commit again, re-run all its jobs: a rerun of the failed jobs alone leaves the hosted macOS jobs skipped.\n",
    );
    const gaveWay = { stopped: { stop: "gave-way", run: run(901, { name: "After the merge" }) }, because: "gave-way", waitedMs: 61 * MINUTE, heldBy: [] };
    expect(turnSummary(gaveWay)).toContain(`Gave way to run [901](https://github.com/${repository}/actions/runs/901)`);
    expect(turnSummary(gaveWay)).toContain("This run is cancelled and reports nothing.");
  });

  it("stops also when its turn has come, and takes the turn while it can't read whether to stop", async () => {
    const options = (stop, logs = []) => ({
      readSwitch: () => false,
      read: () => free,
      stop,
      askedAt: NOW,
      now: () => NOW,
      log: (line) => logs.push(line),
      sleep: async () => {
        throw new Error("never looks again");
      },
    });
    const failed = { stop: "failed", jobs: ["After the merge / Relay checks"] };
    expect(await waitForTurn(options(() => failed))).toMatchObject({ stopped: failed, because: "failed" });
    const logs = [];
    const result = await waitForTurn(
      options(() => {
        throw new Error("gh: Bad Gateway (HTTP 502)");
      }, logs),
    );
    expect(result).toEqual({ because: "turn", waitedMs: 0, heldBy: [] });
    expect(logs).toEqual(["Could not read whether this run stops waiting: gh: Bad Gateway (HTTP 502)"]);
  });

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
    let runsOn = job["runs-on"];
    // Resolve the hosted fallback before enumerating a matrix. Trusted Linux
    // routing must not hide the macOS members from this dependency check.
    if (typeof runsOn === "string" && runsOn.includes("vars.QUEUE_RUNNERS")) {
      runsOn = runInNewContext(runsOn.slice(3, -2), {
        vars: { QUEUE_RUNNERS: "hosted" },
        matrix: { os: "${{ matrix.os }}" },
      });
    }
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
      expect(runnerLabels(job)).toEqual(["ubuntu-24.04"]);
      // Only the wait reads a label: the switch, on the repository.
      const labels = mode === "wait" ? { "pull-requests": "read" } : {};
      expect(job.permissions).toEqual({ actions: "read", contents: "read", ...labels });
      for (const step of job.steps) {
        expect(step.if, step.name ?? step.uses).toBeUndefined();
        if (step.uses) expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
      }
      expect(job.steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
      expect(job.steps.at(-1).run).toBe(`node scripts/hosted-macos-turn.mjs ${mode}`);
      expect(job.steps.at(-1).env.GH_TOKEN).toBe("${{ github.token }}");
      // It reads no pull request's labels.
      expect(job.steps.at(-1).env.PULL_REQUEST).toBeUndefined();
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
    // The line finds the waiting runs by this name, and ci-switches.md names it.
    expect(wait.name).toBe("Wait for its turn");
    expect(wait.needs).toBe("check");
    expect(wait.if).toBe("needs.check.outputs.line != ''");
    // One line for every workflow, so one run at a time gets its turn. Without
    // `queue: max` a third run would cancel the second.
    expect(wait.concurrency).toEqual({ group: "hosted-macos-${{ needs.check.outputs.line }}", queue: "max" });
    expect(new Set(Object.values(LINES)).size).toBe(2);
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
      // A caller of the calling workflow grants exactly them. Only after-merge.yml
      // calls a workflow with a job that asks for more: the one that ends a queue run.
      for (const caller of callersOf(file)) {
        expect(caller.job.permissions, `${caller.file} ${caller.name}`).toEqual(
          caller.file === "after-merge.yml" ? { ...permissions, actions: "write" } : permissions,
        );
      }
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
      "full-verification-of-main.yml macos",
      "macos-provisioning-check.yml check",
      "macos-shared-app.yml build",
      "public-repository.yml desktop",
      "public-repository.yml hmux",
      "public-repository.yml mobile-rust",
      "public-repository.yml shared-protocol",
      "release-launch-check.yml launch",
      "session-starter.yml sign",
      "windows-desktop.yml supply",
    ]);
  });

  it("skips the hosted macOS jobs of a run after the merge that stopped, and cancels one that gave way (#2866)", () => {
    const turn = workflows["hosted-macos-turn.yml"];
    expect(turn.on.workflow_call.outputs.stop.value).toBe("${{ jobs.wait.outputs.stop }}");
    expect(turn.jobs.wait.outputs).toEqual({ stop: "${{ steps.turn.outputs.stop }}" });
    expect(turn.jobs.wait.steps.at(-1).id).toBe("turn");
    const { jobs } = workflows["public-repository.yml"];
    for (const [name, job] of macosJobs(workflows["public-repository.yml"])) {
      expect(job.if, name).toContain("needs.macos-turn.outputs.stop == ''");
    }
    const giveWay = jobs["give-way"];
    expect(giveWay.needs).toBe("macos-turn");
    expect(giveWay.if).toBe("${{ inputs.tier == 'after-merge' && needs.macos-turn.outputs.stop == 'gave-way' }}");
    // It runs nothing of the change: no checkout, only the cancel.
    expect(giveWay.permissions).toEqual({ actions: "write" });
    expect(giveWay.steps).toEqual([
      { name: "Cancel this run", env: { GH_TOKEN: "${{ github.token }}" }, run: 'gh run cancel "$GITHUB_RUN_ID" --repo "$GITHUB_REPOSITORY"' },
    ]);
    // The required result waits for it, so a run that gave way never reports.
    expect(jobs["public-repository"].needs).toContain("give-way");
    // Only after-merge.yml calls the public checks, and it grants the cancel.
    expect(callersOf("public-repository.yml").map(({ file, job }) => [file, job.permissions.actions])).toEqual([["after-merge.yml", "write"]]);
  });

  it("finds a skipped turn under the name the public checks give it", () => {
    const turns = Object.values(workflows["public-repository.yml"].jobs).filter((job) => job.uses === TURN);
    expect(turns.map((job) => job.name)).toEqual([TURN_JOB_NAME]);
  });

  it("gives the release no hosted macOS job after the build", () => {
    // Others stop yielding to a release once all of its parallel build jobs
    // have runners. Every job has to be one of the kinds below, so a new way
    // to pick a runner fails here.
    const { jobs } = workflows["release.yml"];
    const before = (name, seen = new Set()) => {
      for (const need of [jobs[name].needs ?? []].flat()) if (!seen.has(need)) before(need, seen.add(need));
      return seen;
    };
    const macosRunner = "macos-15";
    for (const name of RELEASE_BUILD_JOBS) {
      const job = jobs[name];
      expect(job["runs-on"], name).toBe(macosRunner);
      // GitHub lists it under this name.
      expect(job.name, name).toBeUndefined();
    }
    // Every parallel macOS build job queues together in one stage.
    const stages = new Set(RELEASE_BUILD_JOBS.map((name) => JSON.stringify([jobs[name].needs ?? []].flat().sort())));
    expect(stages.size).toBe(1);
    // The Linux packages run on hosted Linux alone, their supply too (#2866).
    expect(jobs["linux-packages"].uses).toBe("./.github/workflows/linux-desktop-build.yml");
    for (const job of Object.values(workflows["linux-desktop-build.yml"].jobs)) {
      const labels = job.strategy?.matrix?.include?.map(({ runner }) => runner) ?? [job["runs-on"]];
      for (const label of labels) expect(label).toMatch(/^ubuntu-/);
    }
    for (const [name, job] of Object.entries(jobs)) {
      if (RELEASE_BUILD_JOBS.includes(name) || job.uses === "./.github/workflows/linux-desktop-build.yml" || job["runs-on"] === "ubuntu-24.04") continue;
      if (job["runs-on"] === macosRunner && RELEASE_BUILD_JOBS.every((buildName) => before(buildName).has(name))) continue;
      // After the build only the launch check below. Linux signing runs on
      // ubuntu-24.04, so it is skipped above.
      const allowed = {
        // An entitled build's launch check (#1441), which the draft waits for.
        // Its jobs, once queued, are the release's hosted macOS jobs waiting
        // for a runner, so the release has the line again until they start.
        launch: [undefined, "always() && !cancelled() && needs.build.result == 'success' && needs.build.outputs.entitled == 'true'"],
      };
      expect([job["runs-on"], job.if], name).toEqual(allowed[name]);
    }
    expect(jobs["linux-sign"]["runs-on"]).toBe("ubuntu-24.04");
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

    it("lets main and release work start without any request, so it never waits for itself", () => {
      for (const [event, refName] of [["push", "main"], ["workflow_dispatch", "v0.2.84"]]) {
        const result = start(["check"], { GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: refName, GITHUB_WORKFLOW_REF: caller("public-repository.yml", refName) });
        expect(result.status, result.stderr).toBe(0);
        expect(result.output).toBe("");
        expect(result.stdout).toBe(
          `This ${event} run of .github/workflows/public-repository.yml on ${refName} is main or release work, so its hosted macOS jobs never wait.\n`,
        );
      }
    });

    it("starts a merge queue entry's jobs when GitHub can't be read", () => {
      const refName = queueBranch(1574);
      const result = start(["check"], { GITHUB_EVENT_NAME: "merge_group", GITHUB_REF_NAME: refName, GITHUB_WORKFLOW_REF: caller("public-repository.yml", refName) });
      expect(result.status, result.stderr).toBe(0);
      expect(result.output).toBe("");
      expect(result.stdout).toMatch(/^GitHub is unreadable, so this merge queue run starts its hosted macOS jobs now: .*\n$/);
    });

    it("lets a release go first through gh, in a line of the entry's own", () => {
      const directory = mkdtempSync(join(tmpdir(), "dure-macos-turn-gh-"));
      const dispatches = `repos/${repository}/actions/runs?event=workflow_dispatch&per_page=50&exclude_pull_requests=true`;
      const jobs = `repos/${repository}/actions/runs/2/jobs?filter=latest&per_page=100&page=1`;
      writeFileSync(
        join(directory, "gh"),
        `#!${process.execPath}\nconst route = process.argv[3];\n` +
          `const parallel = ${JSON.stringify(RELEASE_BUILD_JOBS)}.map((name) => ({ name, labels: ["macos-15"], status: process.env.BUILD, conclusion: null, runner_name: "", created_at: new Date().toISOString() }));\n` +
          `const supply = { ...parallel[0], name: "linux-packages / Hmux for Linux", labels: ["ubuntu-24.04"], status: "queued" };\n` +
          `if (route.includes("/labels/")) { console.error("gh: Not Found (HTTP 404)"); process.exit(1); }\n` +
          `const answer = route === "rate_limit" ? { resources: { core: { remaining: 1000 } } }\n` +
          `  : route === ${JSON.stringify(dispatches)} ? { workflow_runs: [${JSON.stringify(release(2))}] }\n` +
          `  : route === ${JSON.stringify(jobs)} ? { total_count: parallel.length + 1, jobs: [...parallel, supply] } : null;\n` +
          `if (!answer) process.exit(1);\nconsole.log(JSON.stringify(answer));\n`,
        { mode: 0o755 },
      );
      try {
        const refName = queueBranch(1574);
        const entry = {
          PATH: directory,
          GITHUB_EVENT_NAME: "merge_group",
          GITHUB_REF_NAME: refName,
          GITHUB_WORKFLOW_REF: caller("public-repository.yml", refName),
          GITHUB_RUN_ID: "800",
        };
        const asked = start(["check"], { ...entry, BUILD: "queued" });
        expect(asked.status, asked.stderr).toBe(0);
        expect(asked.output).toMatch(new RegExp(`^line=${QUEUE_LINE_PREFIX}800\\nasked-at=\\d+\\n$`));
        expect(asked.stdout).toBe("The release has hosted macOS jobs waiting for a runner, so this merge queue run lets it have the hosted macOS runners first.\n");
        const free = start(["check"], { ...entry, BUILD: "in_progress" });
        expect(free.output).toBe("");
        expect(free.stdout).toBe("No release asks for hosted macOS runners, so this merge queue run starts its hosted macOS jobs now.\n");
        const waited = start(["wait"], { ...entry, BUILD: "in_progress", ASKED_AT: String(Date.now()) });
        expect(waited.status, waited.stderr).toBe(0);
        expect(waited.stdout).not.toContain("::warning::");
        const late = start(["wait"], { ...entry, BUILD: "queued", ASKED_AT: String(Date.now() - RELEASE_FIRST_LIMIT_MS) });
        expect(late.status, late.stderr).toBe(0);
        expect(late.stdout).toContain("::warning::Stopped letting the release go first");
      } finally {
        rmSync(directory, { recursive: true, force: true });
      }
    });

    it("gives a run after the merge a line of its own, and stops its wait through gh (#2866)", () => {
      const directory = mkdtempSync(join(tmpdir(), "dure-macos-turn-after-"));
      const newer = `repos/${repository}/actions/workflows/after-merge.yml/runs?event=push&status=pending&per_page=10`;
      const passed = `repos/${repository}/actions/workflows/after-merge.yml/runs?branch=main&status=success&per_page=1`;
      const jobs = `repos/${repository}/actions/runs/900/jobs?filter=latest&per_page=100&page=1`;
      writeFileSync(
        join(directory, "gh"),
        `#!${process.execPath}\nconst route = process.argv[3];\nconst { FAILED, NEWER } = process.env;\n` +
          `if (route.includes("/labels/")) { console.error("gh: Not Found (HTTP 404)"); process.exit(1); }\n` +
          `const test = { name: "After the merge / App core checks (tests)", status: "completed", conclusion: FAILED ? "failure" : "success" };\n` +
          `const answer = route === "rate_limit" ? { resources: { core: { remaining: 1000 } } }\n` +
          // Runs 899 (older) and 901 (newer) wait to start.
          `  : route === ${JSON.stringify(newer)} ? { workflow_runs: NEWER ? [{ id: 901, html_url: "https://github.com/${repository}/actions/runs/901" }, { id: 899 }] : [{ id: 899 }] }\n` +
          `  : route === ${JSON.stringify(jobs)} ? { total_count: 1, jobs: [test] }\n` +
          // A run passed ten minutes ago.
          `  : route === ${JSON.stringify(passed)} ? { workflow_runs: [{ id: 898, updated_at: new Date(Date.now() - 600000).toISOString() }] }\n` +
          // Nothing else waits for a runner.
          `  : route.includes("/actions/runs?") ? { workflow_runs: [] } : null;\n` +
          `if (!answer) process.exit(1);\nconsole.log(JSON.stringify(answer));\n`,
        { mode: 0o755 },
      );
      try {
        const environment = {
          PATH: directory,
          GITHUB_EVENT_NAME: "push",
          GITHUB_REF_NAME: "main",
          GITHUB_WORKFLOW_REF: caller("after-merge.yml"),
          GITHUB_RUN_ID: "900",
          GITHUB_RUN_ATTEMPT: "1",
        };
        // It joins without a request, so even an unreadable GitHub can't send it to the shared line.
        const asked = start(["check"], { ...environment, PATH: "/nonexistent" });
        expect(asked.status, asked.stderr).toBe(0);
        expect(asked.output).toMatch(new RegExp(`^line=${AFTER_MERGE_LINE_PREFIX}900\\nasked-at=\\d+\\n$`));
        expect(asked.stdout).toBe("This run after the merge waits for its turn in a line of its own.\n");
        const late = String(Date.now() - GIVE_WAY_AFTER_MS - MINUTE);
        const failed = start(["wait"], { ...environment, FAILED: "1", ASKED_AT: String(Date.now()) });
        expect(failed.status, failed.stderr).toBe(0);
        expect(failed.output).toBe("stop=failed\n");
        expect(failed.stdout).toContain("this run's own checks did not pass (After the merge / App core checks (tests))");
        const gaveWay = start(["wait"], { ...environment, NEWER: "1", ASKED_AT: late });
        expect(gaveWay.status, gaveWay.stderr).toBe(0);
        expect(gaveWay.output).toBe("stop=gave-way\n");
        expect(gaveWay.stdout).toContain(`Gave way to run [901](https://github.com/${repository}/actions/runs/901)`);
        // Not yet an hour, or nothing newer waits: it takes its turn.
        for (const extra of [{ NEWER: "1", ASKED_AT: String(Date.now()) }, { ASKED_AT: late }]) {
          const turn = start(["wait"], { ...environment, ...extra });
          expect(turn.status, turn.stderr).toBe(0);
          expect(turn.output).toBe("");
          expect(turn.stdout).toContain("The turn came ");
        }
        // A dispatch and a rerun are never replaced.
        for (const extra of [{ GITHUB_EVENT_NAME: "workflow_dispatch" }, { GITHUB_RUN_ATTEMPT: "2" }]) {
          const kept = start(["wait"], { ...environment, ...extra, NEWER: "1", ASKED_AT: late });
          expect(kept.status, kept.stderr).toBe(0);
          expect(kept.output).toBe("");
        }
      } finally {
        rmSync(directory, { recursive: true, force: true });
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
      // A QA build dispatched on main is not main or release work.
      const before = Date.now();
      const qaBuild = { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF_NAME: "main", GITHUB_WORKFLOW_REF: caller("control-plane-macos-artifact.yml") };
      const request = { GITHUB_EVENT_NAME: "pull_request", GITHUB_REF_NAME: "7/merge", GITHUB_WORKFLOW_REF: caller("public-repository.yml") };
      for (const environment of [qaBuild, request]) {
        const result = start(["check"], environment);
        expect(result.status, result.stderr).toBe(0);
        const since = Number(result.output.match(/^line=line\nasked-at=(\d+)\n$/)?.[1]);
        expect(since).toBeGreaterThanOrEqual(before);
        expect(since).toBeLessThanOrEqual(Date.now());
        expect(result.stdout).toContain("This run joins the line for hosted macOS runners.");
        expect(result.stdout).toContain("GitHub is unreadable, so this run joins the ordinary line: ");
      }
    });

    it("reads through gh which line a run joins, and whether its turn has come", () => {
      const directory = mkdtempSync(join(tmpdir(), "dure-macos-turn-gh-"));
      const pending = `repos/${repository}/actions/runs?status=pending&per_page=1`;
      writeFileSync(
        join(directory, "gh"),
        `#!${process.execPath}\nconst route = process.argv[3];\n` +
          `const { SWITCH, WAITING } = process.env;\n` +
          // As gh reports a label that does not exist.
          `if (route.includes("/labels/") && !SWITCH) { console.error("gh: Not Found (HTTP 404)"); process.exit(1); }\n` +
          `if (SWITCH && !route.includes("/labels/")) { console.error("gh: Bad Gateway (HTTP 502)"); process.exit(1); }\n` +
          `const answer = route === "rate_limit" ? { resources: { core: { remaining: 1000 } } }\n` +
          `  : route.includes("/labels/") ? { name: SWITCH }\n` +
          `  : route === ${JSON.stringify(pending)} ? { total_count: Number(WAITING), workflow_runs: [] }\n` +
          // Nothing else waits for a runner.
          `  : route.includes("/actions/runs?") ? { workflow_runs: [] } : null;\n` +
          `if (!answer) process.exit(1);\nconsole.log(JSON.stringify(answer));\n`,
        { mode: 0o755 },
      );
      try {
        const environment = {
          PATH: directory,
          GITHUB_EVENT_NAME: "pull_request",
          GITHUB_REF_NAME: "7/merge",
          GITHUB_WORKFLOW_REF: caller("public-repository.yml"),
        };
        expect(start(["check"], { ...environment, WAITING: String(LINE_LIMIT - 1) }).output).toMatch(/^line=line\nasked-at=\d+\n$/);
        expect(start(["check"], { ...environment, WAITING: String(LINE_LIMIT) }).output).toMatch(/^line=line-2\nasked-at=\d+\n$/);
        const waited = start(["wait"], { ...environment, ASKED_AT: String(Date.now()) });
        expect(waited.status, waited.stderr).toBe(0);
        expect(waited.stdout).toContain("### Hosted macOS turn");
        expect(waited.stdout).not.toContain("::warning::");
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
