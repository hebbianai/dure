import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { RECHECK_MS } from "./hosted-macos-turn.mjs";
import {
  API_RESERVE,
  decideGiveWay,
  gaveUp,
  GIVE_WAY_LIMIT_MS,
  giveWay,
  giveWaySummary,
  readPriorityWait,
  WAITED_ENOUGH_MS,
  waitingJob,
} from "./pull-request-turn.mjs";

const repository = "hebbianai/dure";
const MINUTE = 60_000;
const NOW = Date.parse("2026-12-21T05:25:00Z");
const at = (minutes) => new Date(NOW + minutes * MINUTE).toISOString();
const PUBLIC = ".github/workflows/public-repository.yml";
const RELEASE = ".github/workflows/release.yml";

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

function fakeGitHub({ remaining = 4000, groups = [], pushes = [], dispatches = [], jobs = {}, started = at(-2) } = {}) {
  const state = { remaining, groups, pushes, dispatches, jobs, started, fail: null };
  const requested = [];
  const listing = (query) => `repos/${repository}/actions/runs?${query}&exclude_pull_requests=true`;
  const api = (route) => {
    requested.push(route.replace(`repos/${repository}/`, ""));
    if (state.fail) throw state.fail;
    if (route === "rate_limit") return { resources: { core: { remaining: state.remaining } } };
    if (route === `repos/${repository}/actions/runs/700`) return { id: 700, run_started_at: state.started };
    if (route === listing("event=merge_group&per_page=50")) return { workflow_runs: state.groups };
    if (route === listing("event=push&per_page=50")) return { workflow_runs: state.pushes };
    if (route === listing("event=workflow_dispatch&per_page=50")) return { workflow_runs: state.dispatches };
    const id = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)\/jobs\?filter=latest&per_page=100&page=1$/)?.[1];
    if (id && state.jobs[id]) return { total_count: state.jobs[id].length, jobs: state.jobs[id] };
    throw new Error(`unexpected route ${route}`);
  };
  return { api, state, requested };
}

describe("which job a pull request run gives way to", () => {
  it("counts a queued job on a shared hosted machine that has waited a minute or more", () => {
    expect(waitingJob([job("App core checks (tests)")], NOW)?.job.name).toBe("App core checks (tests)");
    expect(waitingJob([job("Windows compile check", { labels: ["windows-2025"] })], NOW)).not.toBeNull();
    expect(waitingJob([job("just queued", { created_at: new Date(NOW - WAITED_ENOUGH_MS + 1000).toISOString() })], NOW)).toBeNull();
  });

  it("leaves out Macs, which have their own line, and jobs that run, wait for approval or have no machine", () => {
    for (const other of [
      job("Desktop checks", { labels: ["macos-15"] }),
      job("build", { labels: ["self-hosted", "macOS"] }),
      job("running", { status: "in_progress" }),
      job("linux-sign", { status: "waiting" }),
      job("behind its group", { status: "pending" }),
      job("unlabelled", { labels: [] }),
      job("no time", { created_at: undefined }),
    ]) {
      expect(waitingJob([other], NOW), other.name).toBeNull();
    }
  });

  it("names the job that has waited longest", () => {
    const found = waitingJob([job("newer", { created_at: at(-3) }), job("older", { created_at: at(-9) })], NOW);
    expect(found).toEqual({ job: expect.objectContaining({ name: "older" }), since: Date.parse(at(-9)) });
  });
});

describe("reading main and release work", () => {
  it("reads queued runs first and stops at the first job it finds", () => {
    const github = fakeGitHub({
      groups: [run(1), run(2, { status: "queued" })],
      jobs: { 1: [job("plan", { status: "completed" })], 2: [job("Select public checks")] },
    });
    const { waiting } = readPriorityWait({ api: github.api, repository, now: NOW });
    expect(waiting).toMatchObject({ run: { id: 2 }, job: { name: "Select public checks" } });
    expect(github.requested).toEqual([
      "rate_limit",
      "actions/runs?event=workflow_dispatch&per_page=50&exclude_pull_requests=true",
      "actions/runs?event=push&per_page=50&exclude_pull_requests=true",
      "actions/runs?event=merge_group&per_page=50&exclude_pull_requests=true",
      "actions/runs/2/jobs?filter=latest&per_page=100&page=1",
    ]);
  });

  it("counts the release and main's pushes, but not finished runs or work outside main and releases", () => {
    const release = run(3, { name: "Release", path: RELEASE, event: "workflow_dispatch", head_branch: "main" });
    const github = fakeGitHub({
      groups: [run(4, { status: "completed" })],
      pushes: [run(5, { event: "push", head_branch: "agent/branch" })],
      dispatches: [run(6, { event: "workflow_dispatch", head_branch: "agent/branch" }), release],
      jobs: { 3: [job("version")] },
    });
    expect(readPriorityWait({ api: github.api, repository, now: NOW }).waiting).toMatchObject({ run: { id: 3 } });
    expect(github.requested.filter((route) => route.includes("/jobs"))).toEqual(["actions/runs/3/jobs?filter=latest&per_page=100&page=1"]);
  });

  it("finds nothing when no such job waits", () => {
    const github = fakeGitHub({ groups: [run(1)], jobs: { 1: [job("tests", { status: "in_progress" })] } });
    expect(readPriorityWait({ api: github.api, repository, now: NOW })).toEqual({ waiting: null });
  });

  it("reads nothing more once fewer than its reserve of API requests remain", () => {
    const github = fakeGitHub({ remaining: API_RESERVE - 1, groups: [run(1)] });
    expect(() => readPriorityWait({ api: github.api, repository, now: NOW })).toThrow(/remain this hour/);
    expect(github.requested).toEqual(["rate_limit"]);
  });
});

describe("deciding", () => {
  const waiting = { run: run(2), job: job("Select public checks"), since: NOW - 4 * MINUTE };

  it("gives way while main or release work waits, within the limit", () => {
    expect(decideGiveWay({ now: NOW, askedAt: NOW - 2 * MINUTE, waiting })).toEqual({
      start: false,
      run: waiting.run,
      reason: 'has the job "Select public checks" waiting 4m 00s for a hosted machine',
    });
  });

  it("goes on when nothing waits, at the limit and when GitHub can't be read", () => {
    expect(decideGiveWay({ now: NOW, askedAt: NOW, waiting: null }).because).toBe("room");
    expect(decideGiveWay({ now: NOW, askedAt: NOW - GIVE_WAY_LIMIT_MS, waiting }).because).toBe("limit");
    expect(decideGiveWay({ now: NOW, askedAt: NOW, problem: "HTTP 502", waiting }).because).toBe("unread");
  });
});

describe("giving way", () => {
  const clock = (start) => {
    let time = start;
    return { now: () => time, sleep: async (ms) => void (time += ms) };
  };

  it("looks again every two minutes while the queue waits, and goes on once it no longer does", async () => {
    const github = fakeGitHub({ groups: [run(2, { status: "queued" })], jobs: { 2: [job("Select public checks")] } });
    const { now, sleep } = clock(NOW);
    const logged = [];
    let looks = 0;
    const result = await giveWay({
      api: (route) => {
        if (route.endsWith("/jobs?filter=latest&per_page=100&page=1") && ++looks === 3) github.state.jobs[2][0].status = "in_progress";
        return github.api(route);
      },
      repository,
      runId: "700",
      now,
      sleep,
      log: (line) => logged.push(line),
    });
    expect(RECHECK_MS).toBe(2 * MINUTE);
    expect(result).toMatchObject({ because: "room", waitedMs: 2 * MINUTE + 2 * RECHECK_MS });
    expect(result.heldBy).toEqual([expect.objectContaining({ run: expect.objectContaining({ id: 2 }) })]);
    expect(logged).toHaveLength(2);
    expect(gaveUp(result)).toBe(false);
    const summary = giveWaySummary(result);
    expect(summary).toContain("At the front of its lane, this run gave way to:");
    expect(summary).toContain("That is 6m 00s after the run started.");
  });

  it("stops giving way 15 minutes after the run started, and warns only then", async () => {
    const github = fakeGitHub({ started: at(-12), groups: [run(2)], jobs: { 2: [job("tests")] } });
    const { now, sleep } = clock(NOW);
    const result = await giveWay({ api: github.api, repository, runId: "700", now, sleep, log: () => {} });
    expect(result).toMatchObject({ because: "limit", waitedMs: 16 * MINUTE });
    expect(gaveUp(result)).toBe(true);
  });

  it("reads nothing more when the run waited out the limit in its lane", async () => {
    const github = fakeGitHub({ started: at(-16), groups: [run(2)], jobs: { 2: [job("tests")] } });
    const { now, sleep } = clock(NOW);
    const result = await giveWay({ api: github.api, repository, runId: "700", now, sleep, log: () => {} });
    expect(result).toMatchObject({ because: "limit", heldBy: [] });
    expect(gaveUp(result)).toBe(false);
    expect(github.requested).toEqual(["actions/runs/700"]);
    expect(giveWaySummary(result)).toContain("15 minutes have passed since the run started");
  });

  it("goes on at once when GitHub can't be read", async () => {
    const broken = fakeGitHub();
    broken.state.fail = new Error("HTTP 502");
    const { now, sleep } = clock(NOW);
    expect((await giveWay({ api: broken.api, repository, runId: "700", now, sleep, log: () => {} })).because).toBe("unread");
  });
});

describe("the plan job of the public checks", () => {
  const workflow = parse(readFileSync(new URL("../.github/workflows/public-repository.yml", import.meta.url), "utf8"));
  const plan = workflow.jobs.plan;
  const evaluate = (source, { event_name, run_id = "5", number = 2866, vars = {} }) =>
    runInNewContext(String(source).trim().replace(/^\$\{\{\s*|\s*\}\}$/g, ""), {
      github: { event_name, run_id, event: event_name === "pull_request" ? { number } : {} },
      vars,
      format: (template, ...values) => template.replace(/\{(\d+)\}/g, (_, index) => String(values[index])),
      endsWith: (text, suffix) => String(text ?? "").toLowerCase().endsWith(String(suffix).toLowerCase()),
    });
  const group = (event_name, options = {}) => evaluate(plan.concurrency.group, { event_name, ...options });

  it("lets pull request runs plan one at a time in three lanes, and every other run at once", () => {
    const lanes = Array.from({ length: 10 }, (_, digit) => group("pull_request", { number: 2860 + digit }));
    expect(new Set(lanes)).toEqual(new Set(["pull-request-turn-a", "pull-request-turn-b", "pull-request-turn-c"]));
    expect(lanes.filter((lane) => lane === "pull-request-turn-c")).toHaveLength(3);
    // A pull request keeps its lane, whatever its run.
    expect(group("pull_request", { number: 2941, run_id: "5" })).toBe(group("pull_request", { number: 2941, run_id: "6" }));
    for (const event of ["merge_group", "push", "workflow_dispatch"]) {
      expect(group(event, { run_id: "5" }), event).not.toBe(group(event, { run_id: "6" }));
      expect(group(event), event).not.toMatch(/^pull-request-turn/);
    }
    // The others wait without a machine instead of replacing each other.
    expect(plan.concurrency.queue).toBe("max");
    expect(plan.concurrency["cancel-in-progress"]).toBeUndefined();
  });

  it("lets a repository variable switch off the lanes and the giving way, without a merge", () => {
    const vars = { PULL_REQUESTS_GIVE_WAY: "off" };
    expect(group("pull_request", { run_id: "5", vars })).not.toBe(group("pull_request", { run_id: "6", vars }));
    expect(group("pull_request", { vars })).not.toMatch(/^pull-request-turn/);
    const step = plan.steps.find((candidate) => candidate.name === "Give way to merges and releases");
    expect(evaluate(step.if, { event_name: "pull_request", vars })).toBe(false);
    expect(evaluate(step.if, { event_name: "pull_request" })).toBe(true);
    expect(evaluate(step.if, { event_name: "merge_group" })).toBe(false);
  });

  it("gives way on pull requests only, never fails the plan, and has time to plan after it", () => {
    const step = plan.steps.find((candidate) => candidate.name === "Give way to merges and releases");
    expect(step["continue-on-error"]).toBe(true);
    expect(step.run).toBe("node scripts/pull-request-turn.mjs");
    // Its last look can come a recheck after the limit, and a look takes a few reads.
    expect(step["timeout-minutes"] * MINUTE).toBeGreaterThanOrEqual(GIVE_WAY_LIMIT_MS + RECHECK_MS + 2 * MINUTE);
    expect(evaluate(plan["timeout-minutes"], { event_name: "pull_request" })).toBeGreaterThanOrEqual(step["timeout-minutes"] + 5);
    // Every other run keeps the plan's own five minutes.
    for (const event of ["merge_group", "push", "workflow_dispatch"]) {
      expect(evaluate(plan["timeout-minutes"], { event_name: event }), event).toBe(5);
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
