import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import {
  API_RESERVE,
  decideGiveWay,
  GIVE_WAY_LIMIT_MS,
  giveWay,
  giveWaySummary,
  LOOK_AGAIN_MS,
  readLongWait,
  STUCK_MS,
  WAITED_ENOUGH_MS,
  waitingJob,
} from "./pull-request-turn.mjs";

const repository = "hebbianai/dure";
const MINUTE = 60_000;
const NOW = Date.parse("2026-12-21T05:25:00Z");
const at = (minutes) => new Date(NOW + minutes * MINUTE).toISOString();
const PUBLIC = ".github/workflows/public-repository.yml";

const run = (id, overrides = {}) => ({
  id,
  name: "Public repository",
  path: PUBLIC,
  event: "merge_group",
  head_branch: `gh-readonly-queue/main/pr-${id}-abc`,
  status: "in_progress",
  html_url: `https://github.com/${repository}/actions/runs/${id}`,
  ...overrides,
});
const job = (name, overrides = {}) => ({
  name,
  status: "queued",
  labels: ["ubuntu-24.04"],
  created_at: at(-5),
  ...overrides,
});

// `queued` is newest first, as GitHub lists it.
function fakeGitHub({ remaining = 4000, queued = [], jobs = {} } = {}) {
  const state = { remaining, queued, jobs, fail: null };
  const requested = [];
  const api = (route) => {
    requested.push(route.replace(`repos/${repository}/`, ""));
    if (state.fail) throw state.fail;
    if (route === "rate_limit") return { resources: { core: { remaining: state.remaining } } };
    if (route === `repos/${repository}/actions/runs?status=queued&per_page=100&exclude_pull_requests=true`) return { workflow_runs: state.queued };
    const id = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
    if (id && state.jobs[id]) return { total_count: state.jobs[id].length, jobs: state.jobs[id] };
    throw new Error(`unexpected route ${route}`);
  };
  return { api, state, requested };
}

describe("which waiting job shows that the machines are full", () => {
  it("counts a queued job on a shared hosted machine that has waited a minute or more", () => {
    expect(waitingJob([job("App core checks (tests)")], NOW)?.job.name).toBe("App core checks (tests)");
    expect(waitingJob([job("Windows compile check", { labels: ["windows-2025"] })], NOW)).not.toBeNull();
    expect(waitingJob([job("just queued", { created_at: new Date(NOW - WAITED_ENOUGH_MS + 1000).toISOString() })], NOW)).toBeNull();
  });

  it("leaves out Macs, which have their own line, and jobs that run, wait for approval or have no machine", () => {
    for (const other of [
      job("Desktop checks", { labels: ["macos-15"] }),
      job("build", { labels: ["self-hosted", "macOS"] }),
      job("on the queue's own machine", { labels: ["dure-queue-v3"] }),
      job("running", { status: "in_progress" }),
      job("linux-sign", { status: "waiting" }),
      job("behind its group", { status: "pending" }),
      job("unlabelled", { labels: [] }),
      job("no time", { created_at: undefined }),
    ]) {
      expect(waitingJob([other], NOW), other.name).toBeNull();
    }
  });

  it("passes over a job stuck for more than an hour, and still sees the others", () => {
    const stuck = job("stuck", { created_at: new Date(NOW - STUCK_MS - 1000).toISOString() });
    expect(waitingJob([stuck], NOW)).toBeNull();
    expect(waitingJob([stuck, job("other")], NOW)?.job.name).toBe("other");
    const github = fakeGitHub({ queued: [run(2), run(1)], jobs: { 1: [stuck], 2: [job("other")] } });
    expect(readLongWait({ api: github.api, repository, now: NOW }).waiting).toMatchObject({ run: { id: 2 } });
  });

  it("names the job that has waited longest", () => {
    const found = waitingJob([job("newer", { created_at: at(-3) }), job("older", { created_at: at(-9) })], NOW);
    expect(found).toEqual({ job: expect.objectContaining({ name: "older" }), since: Date.parse(at(-9)) });
  });
});

describe("reading whether the machines are full", () => {
  it("reads the oldest queued runs first and stops at the first job that has waited long", () => {
    const github = fakeGitHub({
      queued: [run(3), run(2), run(1)],
      jobs: { 1: [job("Desktop checks", { labels: ["macos-15"] })], 2: [job("Select public checks")] },
    });
    const { waiting } = readLongWait({ api: github.api, repository, now: NOW });
    expect(waiting).toMatchObject({ run: { id: 2 }, job: { name: "Select public checks" } });
    expect(github.requested).toEqual([
      "rate_limit",
      "actions/runs?status=queued&per_page=100&exclude_pull_requests=true",
      "actions/runs/1/jobs?filter=latest&per_page=100&page=1",
      "actions/runs/2/jobs?filter=latest&per_page=100&page=1",
    ]);
  });

  it("counts every run's jobs: other pull requests' and dispatches' stand in front of main's too (#4544)", () => {
    for (const other of [
      run(4, { event: "push", head_branch: "main" }),
      run(4, { event: "pull_request", head_branch: "agent/branch" }),
      run(4, { event: "workflow_dispatch", head_branch: "agent/branch" }),
    ]) {
      const github = fakeGitHub({ queued: [other], jobs: { 4: [job("Script checks")] } });
      expect(readLongWait({ api: github.api, repository, now: NOW }).waiting, other.event).toMatchObject({ run: { id: 4 } });
    }
  });

  it("finds nothing when no job has waited long", () => {
    const github = fakeGitHub({ queued: [run(1)], jobs: { 1: [job("tests", { status: "in_progress" }), job("new", { created_at: at(0) })] } });
    expect(readLongWait({ api: github.api, repository, now: NOW })).toEqual({ waiting: null });
  });

  it("reads nothing more once fewer than its reserve of API requests remain", () => {
    const github = fakeGitHub({ remaining: API_RESERVE - 1, queued: [run(1)] });
    expect(() => readLongWait({ api: github.api, repository, now: NOW })).toThrow(/remain this hour/);
    expect(github.requested).toEqual(["rate_limit"]);
  });
});

describe("deciding", () => {
  const waiting = { run: run(2), job: job("Select public checks"), since: NOW - 4 * MINUTE };

  it("gives way while a job waits long, within the limit", () => {
    expect(decideGiveWay({ now: NOW, frontSince: NOW - 2 * MINUTE, waiting })).toEqual({
      start: false,
      run: waiting.run,
      reason: 'has the job "Select public checks" waiting 4m 00s for a hosted machine',
    });
  });

  it("goes on when nothing waits, at the limit and when GitHub can't be read", () => {
    expect(decideGiveWay({ now: NOW, frontSince: NOW, waiting: null }).because).toBe("room");
    expect(decideGiveWay({ now: NOW, frontSince: NOW - GIVE_WAY_LIMIT_MS, waiting }).because).toBe("limit");
    expect(decideGiveWay({ now: NOW, frontSince: NOW, problem: "HTTP 502", waiting }).because).toBe("unread");
  });
});

describe("giving way", () => {
  const clock = (start) => {
    let time = start;
    return { now: () => time, sleep: async (ms) => void (time += ms) };
  };

  it("looks again every minute while the machines are full, and goes on once they no longer are", async () => {
    const github = fakeGitHub({ queued: [run(2)], jobs: { 2: [job("Select public checks")] } });
    const { now, sleep } = clock(NOW);
    const logged = [];
    let looks = 0;
    const result = await giveWay({
      api: (route) => {
        if (route.endsWith("/jobs?filter=latest&per_page=100&page=1") && ++looks === 3) github.state.jobs[2][0].status = "in_progress";
        return github.api(route);
      },
      repository,
      now,
      sleep,
      log: (line) => logged.push(line),
    });
    expect(LOOK_AGAIN_MS).toBe(MINUTE);
    expect(result).toMatchObject({ because: "room", waitedMs: 2 * LOOK_AGAIN_MS });
    expect(result.heldBy).toEqual([expect.objectContaining({ run: expect.objectContaining({ id: 2 }) })]);
    expect(logged).toHaveLength(2);
    const summary = giveWaySummary(result);
    expect(summary).toContain("This run gave way to:");
    expect(summary).toContain("That is 2m 00s after its turn came to look.");
  });

  it("stops giving way 15 minutes after it came to the front, however long it stood in line", async () => {
    const github = fakeGitHub({ queued: [run(2)], jobs: { 2: [job("tests")] } });
    const { now, sleep } = clock(NOW);
    const result = await giveWay({ api: github.api, repository, now, sleep, log: () => {} });
    expect(result).toMatchObject({ because: "limit", waitedMs: 15 * MINUTE });
    expect(giveWaySummary(result)).toContain("gave way for 15 minutes");
  });

  it("goes on at once when GitHub can't be read", async () => {
    const broken = fakeGitHub();
    broken.state.fail = new Error("HTTP 502");
    const { now, sleep } = clock(NOW);
    expect((await giveWay({ api: broken.api, repository, now, sleep, log: () => {} })).because).toBe("unread");
  });
});

describe("the plan job of the public checks", () => {
  const workflow = parse(readFileSync(new URL("../.github/workflows/public-repository.yml", import.meta.url), "utf8"));
  const plan = workflow.jobs.plan;
  const evaluate = (source, { event_name, run_id = "5", ref_type = "branch", ref_name = "agent/branch", vars = {} }) =>
    runInNewContext(String(source).trim().replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
      github: { event_name, run_id, ref_type, ref_name },
      vars,
      format: (template, ...values) => template.replace(/\{(\d+)\}/g, (_, index) => String(values[index])),
    });
  const group = (event_name, options = {}) => evaluate(plan.concurrency.group, { event_name, ...options });
  const step = plan.steps.find((candidate) => candidate.name === "Give way to merges and releases");
  const LINE = "hosted-linux-line";
  // What stands in line, and what goes first.
  const WAITS = [["pull_request", { ref_name: "4544/merge" }], ["workflow_dispatch"]];
  const FIRST = [
    ["merge_group", { ref_name: "gh-readonly-queue/main/pr-1-abc" }],
    ["push", { ref_name: "main" }],
    ["workflow_dispatch", { ref_name: "main" }],
    ["workflow_dispatch", { ref_type: "tag", ref_name: "v0.3.84" }],
  ];

  it("lets pull request runs and dispatches on a branch plan one at a time, and main, its queue and a release at once", () => {
    for (const [event, options] of WAITS) {
      expect(group(event, options), event).toBe(LINE);
      expect(evaluate(step.if, { event_name: event, ...options }), event).toBe(true);
    }
    for (const [event, options] of FIRST) {
      expect(group(event, { ...options, run_id: "5" }), event).not.toBe(group(event, { ...options, run_id: "6" }));
      expect(group(event, options), event).not.toBe(LINE);
      expect(evaluate(step.if, { event_name: event, ...options }), event).toBe(false);
    }
    // The others wait without a machine instead of replacing each other.
    expect(plan.concurrency.queue).toBe("max");
    expect(plan.concurrency["cancel-in-progress"]).toBeUndefined();
  });

  it("lets a repository variable switch off the line and the giving way, without a merge", () => {
    const vars = { PULL_REQUESTS_GIVE_WAY: "off" };
    for (const [event, options] of WAITS) {
      expect(group(event, { ...options, vars, run_id: "5" })).not.toBe(group(event, { ...options, vars, run_id: "6" }));
      expect(evaluate(step.if, { event_name: event, ...options, vars })).toBe(false);
    }
  });

  it("never fails the plan, and has time to plan after it", () => {
    expect(step["continue-on-error"]).toBe(true);
    expect(step.run).toBe("node scripts/pull-request-turn.mjs");
    // Its last look can come a recheck after the limit, and a look takes a few reads.
    expect(step["timeout-minutes"] * MINUTE).toBeGreaterThanOrEqual(GIVE_WAY_LIMIT_MS + LOOK_AGAIN_MS + 2 * MINUTE);
    for (const [event] of WAITS) {
      expect(evaluate(plan["timeout-minutes"], { event_name: event }), event).toBeGreaterThanOrEqual(step["timeout-minutes"] + 5);
    }
    // What goes first keeps the plan's own five minutes.
    for (const [event, options] of FIRST) {
      expect(evaluate(plan["timeout-minutes"], { event_name: event, ...options }), event).toBe(5);
    }
    // It needs the repository's scripts and Node, which the steps before it set up.
    const index = plan.steps.indexOf(step);
    expect(plan.steps.slice(0, index).map((candidate) => candidate.uses?.split("@")[0] ?? candidate.name)).toEqual([
      "actions/checkout",
      "Fetch the pinned Node",
      "actions/setup-node",
    ]);
  });
});
