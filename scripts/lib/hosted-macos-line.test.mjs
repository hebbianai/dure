import { describe, expect, it } from "vitest";
import {
  afterMergeStop,
  decideTurn,
  FRONT_LIMIT_MS,
  GIVE_WAY_AFTER_MS,
  GIVE_WAY_WHILE_PASSED_MS,
  lastMove,
  STALL_LIMIT_MS,
  TURN_JOB_NAME,
  UNREADABLE_MS,
} from "./hosted-macos-line.mjs";

const MINUTE = 60_000;
const NOW = Date.parse("2026-12-12T19:00:00Z");
const at = (minutes) => new Date(NOW + minutes * MINUTE).toISOString();

const run = (id, overrides = {}) => ({ id, created_at: at(-30), ...overrides });
// Queued jobs list an empty runner name, and skipped jobs none at all.
const job = (label, status, overrides = {}) => ({
  name: `${label} ${status}`,
  labels: [label],
  status,
  conclusion: status === "completed" ? "success" : null,
  runner_name: status === "queued" ? "" : "GitHub Actions 1000000001",
  created_at: at(-10),
  started_at: at(-5),
  ...overrides,
});
const linux = (status) => job("ubuntu-24.04", status);
const mac = (status, overrides) => job("macos-15", status, overrides);
const skippedMac = mac("completed", { conclusion: "skipped", runner_name: null });
// A run whose plan selects no hosted macOS job skips the turn itself, and GitHub
// then lists the calling job under its own name, without labels or a runner.
const skippedTurn = { name: TURN_JOB_NAME, labels: [], status: "completed", conclusion: "skipped", runner_name: null };

const state = (overrides = {}) => ({
  now: NOW,
  askedAt: NOW,
  frontSince: NOW,
  switchedOff: false,
  release: null,
  main: [],
  movedAt: NOW,
  ahead: [],
  ...overrides,
});
const entry = (id, ...jobs) => ({ run: run(id), jobs });

describe("whose turn it is on the hosted macOS runners", () => {
  it("is the front run's when nothing waits for one", () => {
    expect(decideTurn(state())).toEqual({ start: true, because: "turn" });
    // Jobs on a runner are out of the way, and so are Linux jobs that wait.
    expect(
      decideTurn(state({ main: [entry(1, mac("in_progress"), linux("queued"))], ahead: [entry(2, mac("in_progress"), linux("queued"))] })),
    ).toEqual({ start: true, because: "turn" });
  });

  it("is the merge queue's while one of its jobs waits for a runner, however long that takes", () => {
    const waiting = entry(1574, mac("in_progress"), mac("queued", { created_at: at(-200) }));
    expect(decideTurn(state({ main: [waiting] }))).toEqual({
      start: false,
      run: waiting.run,
      reason: "has hosted macOS jobs waiting for a runner",
    });
    // The front run has stood there for four hours; the queue still moves.
    expect(decideTurn(state({ main: [waiting], frontSince: NOW - 240 * MINUTE, movedAt: NOW - 80 * MINUTE })).start).toBe(false);
  });

  it("is a main or queue run's until its plan has shown which jobs it needs", () => {
    const planning = entry(8, linux("in_progress"));
    expect(decideTurn(state({ main: [planning] })).reason).toBe("has not started its hosted macOS jobs yet");
    // GitHub lists a stage's jobs one by one, so a skipped one says nothing about
    // the next.
    expect(decideTurn(state({ main: [entry(8, linux("completed"), skippedMac)] })).start).toBe(false);
    // A frontend change skips the turn and still runs its Linux checks.
    expect(decideTurn(state({ main: [entry(8, linux("in_progress"), skippedTurn, skippedMac)] })).start).toBe(true);
    // A turn that runs is listed as "<name> / <job>", or not finished.
    for (const other of [
      { ...skippedTurn, name: `${TURN_JOB_NAME} / Wait for its turn` },
      { ...skippedTurn, status: "in_progress", conclusion: null },
    ]) {
      expect(decideTurn(state({ main: [entry(8, linux("completed"), other)] })).start).toBe(false);
    }
  });

  it("comes one run at a time", () => {
    const before = entry(7, mac("in_progress"), mac("queued"));
    expect(decideTurn(state({ ahead: [before] }))).toEqual({
      start: false,
      run: before.run,
      reason: "had its turn before and still waits for a hosted macOS runner",
    });
  });

  it("is not held by a run that was cancelled or needs no hosted macOS runner", () => {
    for (const jobs of [
      [mac("completed", { conclusion: "cancelled", runner_name: null })],
      [linux("queued")],
      [skippedTurn, skippedMac, linux("queued")],
      [],
    ]) {
      expect(decideTurn(state({ ahead: [{ run: run(7), jobs }] })).start, JSON.stringify(jobs)).toBe(true);
    }
  });
});

describe("a release", () => {
  const release = (...jobs) => ({ run: run(10), jobs });
  const named = (name, status, overrides) => mac(status, { name, ...overrides });
  const preflight = named("host-preflight", "completed");
  const hmux = (status, overrides) => named("macos-hmux", status, overrides);
  const backend = (status, overrides) => named("macos-backend", status, overrides);
  const build = (status, overrides) => named("build", status, overrides);
  const allBuilds = (status = "in_progress", overrides) => [
    hmux(status, overrides),
    backend(status, overrides),
    build(status, overrides),
  ];
  // The Linux supply runs on hosted Linux, and holds no one (#2866).
  const supply = (status) => ({ ...linux(status), name: "linux-packages / Hmux for Linux" });
  const decide = (jobs, overrides = {}) => decideTurn(state({ release: release(...jobs), ...overrides }));

  it("goes first until every parallel macOS build job has a runner", () => {
    for (const [jobs, reason] of [
      // GitHub lists a stage's jobs only once they are queued.
      [[], "has not queued its builds yet"],
      [[linux("completed"), named("host-preflight", "queued")], "has hosted macOS jobs waiting for a runner"],
      [[preflight], "has not queued its builds yet"],
      // Partial listing of the parallel stage still holds the line.
      [[preflight, hmux("in_progress")], "has not queued its builds yet"],
      [[preflight, hmux("in_progress"), backend("in_progress")], "has not queued its builds yet"],
      [[preflight, hmux("in_progress"), backend("queued"), build("in_progress"), supply("in_progress")], "has hosted macOS jobs waiting for a runner"],
      [[preflight, hmux("in_progress"), backend("in_progress"), build("queued"), supply("in_progress")], "has hosted macOS jobs waiting for a runner"],
      // An approval the build waits for, with and without its labels.
      [[preflight, hmux("in_progress"), backend("in_progress"), build("waiting"), supply("in_progress")], "has hosted macOS jobs waiting for a runner"],
      [[preflight, hmux("in_progress"), backend("in_progress"), build("waiting", { labels: [] }), supply("in_progress")], "has hosted macOS jobs waiting for a runner"],
    ]) {
      expect(decide(jobs, { frontSince: NOW - 290 * MINUTE })).toEqual({ start: false, run: run(10), reason });
    }
  });

  it("lets the line go on for the rest of it, which needs no other hosted macOS runner", () => {
    expect(decide([preflight, ...allBuilds("in_progress"), supply("in_progress")])).toEqual({ start: true, because: "turn" });
    // Nor does its Linux supply, waiting for a Linux runner or not yet listed.
    expect(decide([preflight, ...allBuilds("in_progress"), supply("queued")])).toEqual({ start: true, because: "turn" });
    expect(decide([preflight, ...allBuilds("in_progress")])).toEqual({ start: true, because: "turn" });
    expect(decide([preflight, ...allBuilds("completed"), supply("completed"), linux("in_progress")]).start).toBe(true);
    // A release whose checks failed skips all builds, and one without Linux skips one.
    const skipped = { conclusion: "skipped", runner_name: null };
    expect(decide([named("host-preflight", "completed", { conclusion: "failure" }), ...allBuilds("completed", skipped), named("linux-packages", "completed", skipped)]).start).toBe(true);
    expect(decide([preflight, ...allBuilds("in_progress"), named("linux-packages", "completed", skipped)]).start).toBe(true);
    // A build on the maintainers' own machine needs no hosted runner.
    expect(decide([...allBuilds("queued", { labels: ["self-hosted", "macOS"] }), supply("in_progress")]).start).toBe(true);
    // The queue and the run before still count then.
    expect(decide([preflight, ...allBuilds("in_progress"), supply("in_progress")], { main: [entry(6, mac("queued"))] }).run.id).toBe(6);
  });

  it("gets the line back while a job it runs again waits for a runner", () => {
    expect(decide([preflight, hmux("completed"), backend("completed"), build("queued"), supply("completed")])).toMatchObject({ start: false, run: run(10) });
    expect(decide([preflight, hmux("completed"), backend("completed"), build("in_progress"), supply("completed")]).start).toBe(true);
  });

  it("gets the line back while an entitled build's launch check waits for runners, and only then", () => {
    const done = [preflight, ...allBuilds("completed"), supply("completed")];
    const launch = (label, status) => job(label, status, { name: `launch / Launch on ${label}` });
    expect(decide([...done, launch("macos-15", "queued"), launch("macos-26", "in_progress")])).toEqual({
      start: false,
      run: run(10),
      reason: "has hosted macOS jobs waiting for a runner",
    });
    expect(decide([...done, launch("macos-15", "in_progress"), launch("macos-26", "in_progress")]).start).toBe(true);
    // An unentitled build skips it.
    expect(decide([...done, named("launch", "completed", { conclusion: "skipped", runner_name: null })]).start).toBe(true);
  });

  it("is let go after the longest time a run may stand at the front", () => {
    // GitHub ends the job that waits after six hours, which would fail the run's
    // checks.
    expect(FRONT_LIMIT_MS).toBeLessThan(330 * MINUTE);
    expect(decide([build("queued")], { frontSince: NOW - FRONT_LIMIT_MS })).toEqual({ start: true, because: "front" });
  });
});

describe("a queue that stands still", () => {
  const stuck = entry(1398, mac("queued", { created_at: at(-100) }));

  it("stops holding others once nothing has moved for the limit", () => {
    expect(decideTurn(state({ main: [stuck], movedAt: NOW - STALL_LIMIT_MS + 1 })).start).toBe(false);
    expect(decideTurn(state({ main: [stuck], movedAt: NOW - STALL_LIMIT_MS }))).toEqual({ start: true, because: "stalled" });
  });

  it("still lets only one run pass at a time", () => {
    const before = entry(7, mac("queued"));
    expect(decideTurn(state({ main: [stuck], movedAt: 0, ahead: [before] }))).toMatchObject({ start: false, run: before.run });
    // That one is forgotten when it waited as long itself.
    const old = entry(7, mac("queued", { created_at: at(-90) }), mac("queued"));
    expect(decideTurn(state({ main: [stuck], movedAt: 0, ahead: [old] }))).toEqual({ start: true, because: "stalled" });
    // With a queue that moves, only that run is to blame.
    expect(decideTurn(state({ ahead: [old] }))).toEqual({ start: true, because: "stuck" });
  });

  it("moves with a landing, a new or restarted run, and a job that is queued or gets a runner", () => {
    const landed = run(1, { created_at: at(-40) });
    const started = run(2, { created_at: at(-70) });
    const waited = entry(1398, mac("queued", { created_at: at(-100) }));
    expect(lastMove({ runs: [started, landed], main: [waited] })).toBe(NOW - 40 * MINUTE);
    // A rerun keeps the time the run was created.
    expect(lastMove({ runs: [run(5, { created_at: at(-200), run_started_at: at(-2) })], main: [] })).toBe(NOW - 2 * MINUTE);
    const served = entry(3, mac("in_progress", { created_at: at(-60), started_at: at(-12) }), linux("in_progress"));
    expect(lastMove({ runs: [started, landed], main: [served] })).toBe(NOW - 12 * MINUTE);
    // A push run can stand behind another for hours before it queues its jobs.
    expect(lastMove({ runs: [], main: [entry(4, mac("queued", { created_at: at(-1) }))] })).toBe(NOW - MINUTE);
    // Linux jobs and skipped ones are no progress on these runners.
    expect(lastMove({ runs: [], main: [entry(4, linux("in_progress"), skippedMac)] })).toBe(0);
  });
});

describe("the rule switched off", () => {
  const off = (overrides) => decideTurn(state({ switchedOff: true, askedAt: NOW - 10 * MINUTE, ...overrides }));
  const busy = entry(1398, mac("queued"));

  it("is the one before it: 90 minutes for main and its queue since the run asked, even if they move", () => {
    expect(off({ main: [busy] })).toEqual({ start: false, run: busy.run, reason: "has hosted macOS jobs waiting for a runner" });
    expect(off({ main: [busy], askedAt: NOW - 90 * MINUTE })).toEqual({ start: true, because: "switched off" });
    expect(off({ main: [entry(1, mac("in_progress"))] })).toEqual({ start: true, because: "switched off" });
  });

  it("is five hours for a release until it is finished, also since the run asked", () => {
    const release = {
      run: run(10),
      jobs: [
        mac("in_progress", { name: "macos-hmux" }),
        mac("in_progress", { name: "macos-backend" }),
        mac("in_progress", { name: "build" }),
        mac("in_progress", { name: "linux-packages / Hmux for Linux" }),
      ],
    };
    expect(decideTurn(state({ release })).start).toBe(true);
    expect(off({ release, askedAt: NOW - 299 * MINUTE })).toMatchObject({ start: false, run: run(10) });
    expect(off({ release, askedAt: NOW - 300 * MINUTE })).toEqual({ start: true, because: "switched off" });
  });

  it("waits for no run that had its turn before", () => {
    const before = [entry(7, mac("queued")), entry(8, mac("queued"))];
    expect(off({ ahead: before })).toEqual({ start: true, because: "switched off" });
    expect(decideTurn(state({ ahead: before })).start).toBe(false);
  });
});

describe("a state that can't be read", () => {
  // Minutes since the run asked, and since GitHub stopped answering.
  const broken = (asked, failing, overrides = {}) =>
    decideTurn(state({ askedAt: NOW - asked * MINUTE, problem: "HTTP 502", problemSince: NOW - failing * MINUTE, ...overrides }));

  it("keeps the run waiting up to the limit since it asked, then lets it start", () => {
    expect(UNREADABLE_MS).toBe(10 * MINUTE);
    expect(broken(0, 0)).toEqual({ start: false, run: null, reason: "The check failed: HTTP 502" });
    expect(broken(89, 89).start).toBe(false);
    expect(broken(90, 90)).toEqual({ start: true, because: "unreadable" });
    // So the line does not stand still for another 90 minutes at each new front.
    expect(broken(200, 10)).toEqual({ start: true, because: "unreadable" });
    // A single failed look ends nobody's wait.
    expect(broken(200, 9).start).toBe(false);
  });

  it("holds nobody who waited ten minutes while the rule is switched off", () => {
    expect(broken(10, 0, { switchedOff: true })).toEqual({ start: true, because: "unreadable" });
    expect(broken(9, 9, { switchedOff: true }).start).toBe(false);
  });
});

describe("the flood of 2026-12-12", () => {
  // 14 pull requests, two hosted macOS jobs each, and a merge queue whose next
  // entry starts when the one before lands. Five runners, 20 minutes a job. A
  // free runner takes the oldest waiting job.
  const RUNNERS = 5;
  const JOB_MINUTES = 20;
  const QUEUE_ENTRIES = 6;

  function simulate(mayPass) {
    let minute = 0;
    const jobs = [];
    const add = (owner, count) => {
      for (let index = 0; index < count; index += 1) jobs.push({ owner, created: minute, started: null });
    };
    const of = (owner) => jobs.filter((candidate) => candidate.owner === owner);
    const asJobs = (owner) =>
      of(owner).map(({ created, started }) =>
        mac(started === null ? "queued" : started + JOB_MINUTES <= minute ? "completed" : "in_progress", {
          created_at: at(created),
          started_at: at(started ?? created),
        }),
      );
    const done = (owner) => of(owner).every(({ started }) => started !== null && started + JOB_MINUTES <= minute);
    const line = Array.from({ length: 14 }, (_, index) => `pull request ${index + 1}`);
    const passed = [];
    const waits = [];
    let mostAhead = 0;
    let landed = 0;
    let idle = 0;
    add("entry 0", 2);
    while (landed < QUEUE_ENTRIES || line.length > 0 || !passed.every(done)) {
      const current = `entry ${landed}`;
      if (landed < QUEUE_ENTRIES && done(current)) {
        waits.push(Math.max(...of(current).map(({ created, started }) => started - created)));
        landed += 1;
        if (landed < QUEUE_ENTRIES) {
          add(`entry ${landed}`, 2);
          const before = jobs.filter(({ owner, started }) => owner.startsWith("pull") && started === null);
          mostAhead = Math.max(mostAhead, before.length);
        }
      }
      // Each pass is one look at the front of the line, as the next run gets there.
      while (line.length > 0) {
        const unfinished = landed < QUEUE_ENTRIES ? [{ run: run(landed), jobs: asJobs(`entry ${landed}`) }] : [];
        const look = state({
          now: NOW + minute * MINUTE,
          frontSince: NOW + minute * MINUTE,
          main: unfinished,
          movedAt: NOW + minute * MINUTE,
          ahead: passed.map((owner) => ({ run: { id: owner }, jobs: asJobs(owner) })),
        });
        if (!mayPass(look)) break;
        const owner = line.shift();
        passed.push(owner);
        add(owner, 2);
      }
      const free = RUNNERS - jobs.filter(({ started }) => started !== null && started + JOB_MINUTES > minute).length;
      const waiting = jobs.filter(({ started }) => started === null).slice(0, free);
      for (const next of waiting) next.started = minute;
      if (line.length > 0 && free > waiting.length) idle += 1;
      minute += 1;
      if (minute > 2_000) throw new Error("the line never ends");
    }
    return { order: passed, waits, mostAhead, idle, minutes: minute };
  }
  const decided = (look) => decideTurn(look).start;
  // What the turn asked until then: main and the queue, not the run before.
  const onlyYielding = (look) => decideTurn({ ...look, ahead: [] }).start;

  it("no longer puts the waiting pull requests in front of the queue's next entry", () => {
    const flood = simulate(onlyYielding);
    const line = simulate(decided);
    expect(flood.mostAhead).toBeGreaterThan(20);
    expect(Math.max(...flood.waits)).toBeGreaterThan(90);
    // Now an entry waits at most for the one run that had its turn, and for jobs
    // that run already.
    expect(line.mostAhead).toBeLessThanOrEqual(2);
    expect(Math.max(...line.waits)).toBeLessThanOrEqual(JOB_MINUTES);
  });

  it("keeps the order and the runners busy, and is done sooner", () => {
    const flood = simulate(onlyYielding);
    const line = simulate(decided);
    expect(line.order).toEqual(Array.from({ length: 14 }, (_, index) => `pull request ${index + 1}`));
    // Minutes with a free runner while someone stood in the line.
    expect(line.idle).toBeLessThanOrEqual(10);
    expect(line.minutes).toBeLessThan(flood.minutes);
  });
});

describe("a run after the merge that stops waiting (#2866)", () => {
  // Run 50749715253 waited 9 h 38 min in the line with a test that had failed at
  // the start, while 228 newer runs were replaced behind it.
  const own = (name, conclusion) => ({ name: `After the merge / ${name}`, status: "completed", conclusion });
  const turn = own(`${TURN_JOB_NAME} / Join the line`, "success");
  const late = NOW - GIVE_WAY_AFTER_MS;
  const newer = [run(9, { status: "pending" }), run(8, { status: "pending" })];
  // What it reads, and which of it it asked for.
  const stop = ({ jobs = [turn], waiting = [], passedAt = NOW - MINUTE, ...overrides } = {}) => {
    const reads = [];
    const answer = afterMergeStop({
      now: NOW,
      askedAt: NOW - 10 * MINUTE,
      event: "push",
      attempt: 1,
      jobs: () => (reads.push("jobs"), jobs),
      newer: () => (reads.push("newer"), waiting),
      lastPassedAt: () => (reads.push("passed"), passedAt),
      ...overrides,
    });
    return { answer, reads };
  };

  it("stops at once when one of its own jobs failed, timed out or was cancelled, and names them", () => {
    const jobs = [
      turn,
      own("App core checks (tests)", "failure"),
      own("App core checks (backends)", "timed_out"),
      own("Script checks (scripts)", "cancelled"),
      own("Documentation checks", "success"),
      own("Relay checks", "skipped"),
      own("Frontend checks", null),
    ];
    const names = ["App core checks (tests)", "App core checks (backends)", "Script checks (scripts)"].map((name) => `After the merge / ${name}`);
    expect(stop({ jobs })).toEqual({ answer: { stop: "failed", jobs: names }, reads: ["jobs"] });
    // Also a dispatch or a rerun, which nothing replaces, and before any newer run waits.
    expect(stop({ jobs, event: "workflow_dispatch" }).answer).toMatchObject({ stop: "failed" });
    expect(stop({ jobs, attempt: 2 }).answer).toMatchObject({ stop: "failed" });
  });

  it("doesn't count its turn's own jobs, and reads nothing more within the hour", () => {
    const jobs = [own(`${TURN_JOB_NAME} / Wait for its turn`, "cancelled"), own("App core checks (tests)", null), own("Desktop checks", "success")];
    expect(stop({ jobs, waiting: newer })).toEqual({ answer: null, reads: ["jobs"] });
  });

  it("gives way after an hour in line, to a newer push's run that waits behind it", () => {
    expect(GIVE_WAY_AFTER_MS).toBe(60 * MINUTE);
    expect(stop({ waiting: newer, askedAt: late + 1 }).answer).toBeNull();
    expect(stop({ waiting: newer, askedAt: late })).toEqual({ answer: { stop: "gave-way", run: newer[0] }, reads: ["jobs", "newer", "passed"] });
    // Nothing newer waits, so it keeps its place however long it waited.
    expect(stop({ askedAt: NOW - 5 * 60 * MINUTE })).toEqual({ answer: null, reads: ["jobs", "newer"] });
  });

  it("keeps its place once no run after the merge passed for three hours, so its macOS checks still run", () => {
    expect(GIVE_WAY_WHILE_PASSED_MS).toBe(3 * 60 * MINUTE);
    expect(stop({ waiting: newer, askedAt: late, passedAt: NOW - GIVE_WAY_WHILE_PASSED_MS + 1 }).answer).toMatchObject({ stop: "gave-way" });
    for (const passedAt of [NOW - GIVE_WAY_WHILE_PASSED_MS, Number.NaN]) {
      expect(stop({ waiting: newer, askedAt: late, passedAt }).answer, String(passedAt)).toBeNull();
    }
  });

  it("never gives way for a dispatch or a rerun, which stand in groups of their own", () => {
    for (const overrides of [{ event: "workflow_dispatch" }, { attempt: 2 }, { attempt: Number.NaN }]) {
      expect(stop({ waiting: newer, askedAt: late, ...overrides }), JSON.stringify(overrides)).toEqual({ answer: null, reads: ["jobs"] });
    }
  });
});
