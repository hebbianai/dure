import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  MAX_TRIES,
  MAX_UNSEEN_READS,
  mergeThroughQueue,
  placeNext,
  POLL_MS,
  removalReason,
  CONFLICTING_READS,
} from "./enqueue-pull-request.mjs";

const HEAD = "a".repeat(40);
const MERGED = "c".repeat(40);
const removal = (id, reason) => ({ id, reason, beforeCommit: { oid: "d".repeat(40) } });
const open = ({ entry = null, removed = null, ...overrides } = {}) => ({
  id: "PR_1",
  state: "OPEN",
  headRefOid: HEAD,
  isMergeQueueEnabled: true,
  mergeCommit: null,
  mergeQueueEntry: entry,
  timelineItems: { nodes: removed ? [removed] : [] },
  ...overrides,
});
const queued = (position, removed = null) => open({ entry: { state: "AWAITING_CHECKS", position }, removed });
// Unmergeable in the queue; `mergeable` says whether with main (CONFLICTING) or only with an entry ahead.
const unmergeable = (position, mergeable = "CONFLICTING") => open({ entry: { state: "UNMERGEABLE", position }, mergeable });
const merged = open({ state: "MERGED", mergeCommit: { oid: MERGED } });

// Each read takes the next reading; an Error is thrown, and the last one repeats.
async function land(readings, { refuse = null, takeOutFails = false } = {}) {
  const calls = { enqueued: [], takenOut: [], sleeps: [], logs: [], reads: 0 };
  const result = await mergeThroughQueue({
    read: () => {
      const reading = readings[Math.min(calls.reads, readings.length - 1)];
      calls.reads += 1;
      if (reading instanceof Error) throw reading;
      return reading;
    },
    enqueue: (pull) => {
      if (refuse) throw new Error(refuse);
      calls.enqueued.push(pull.headRefOid);
    },
    takeOut: (pull) => {
      if (takeOutFails) throw new Error("HTTP 502");
      calls.takenOut.push(pull.id);
    },
    describeRemoval: ({ reason }) => reason,
    sleep: async (milliseconds) => calls.sleeps.push(milliseconds),
    log: (line) => calls.logs.push(line),
  });
  return { result, ...calls };
}

describe("merging through the merge queue", () => {
  it("enqueues the head it read and waits until the queue merges it", async () => {
    const { result, enqueued, sleeps, logs } = await land([open(), queued(2), queued(2), queued(1), merged]);
    expect(result).toEqual({ outcome: "merged", detail: MERGED });
    expect(enqueued).toEqual([HEAD]);
    expect(sleeps).toEqual(Array(4).fill(POLL_MS));
    // One line per change, not per read.
    expect(logs).toEqual([
      "In the merge queue at position 2: awaiting checks",
      "In the merge queue at position 1: awaiting checks",
    ]);
  });

  it("only waits for a pull request that is queued already, so it can run again", async () => {
    const { result, enqueued } = await land([queued(1), merged]);
    expect(result.outcome).toBe("merged");
    expect(enqueued).toEqual([]);
  });

  it("changes nothing when the pull request has ended or its base has no merge queue", async () => {
    for (const [pull, expected] of [
      [merged, { outcome: "merged", detail: MERGED }],
      [open({ state: "CLOSED" }), { outcome: "not merged", detail: "the pull request was closed" }],
      [open({ isMergeQueueEnabled: false }), { outcome: "no merge queue", detail: "the base branch takes merges directly" }],
    ]) {
      const { result, enqueued, sleeps } = await land([pull]);
      expect(result).toEqual(expected);
      expect(enqueued).toEqual([]);
      expect(sleeps).toEqual([]);
    }
  });

  it("reports why the queue refused the pull request", async () => {
    const { result, sleeps } = await land([open()], { refuse: "Pull request has merge conflicts" });
    expect(result).toEqual({
      outcome: "not merged",
      detail: "it could not be added to the merge queue: Pull request has merge conflicts",
    });
    expect(sleeps).toEqual([]);
  });

  it("goes on when the pull request was queued although the call failed", async () => {
    const lost = await land([open(), queued(1), queued(1), merged], { refuse: "HTTP 502" });
    expect(lost.result).toEqual({ outcome: "merged", detail: MERGED });
    const landed = await land([open(), merged], { refuse: "Pull request is already merged" });
    expect(landed.result).toEqual({ outcome: "merged", detail: MERGED });
    const unreadable = land([open(), new Error("HTTP 502")], { refuse: "HTTP 502" });
    await expect(unreadable).rejects.toThrow("HTTP 502");
  });

  it("ends when the queue gives the pull request back", async () => {
    const { result } = await land([open(), queued(1), open({ removed: removal("R1", "failed_checks") })]);
    expect(result).toEqual({ outcome: "not merged", detail: "the merge queue removed it: failed_checks" });
  });

  it("looks twice at a removal by hand, because --next puts the entry back", async () => {
    const moved = open({ removed: removal("R1", "manual") });
    const back = await land([open(), queued(3), moved, queued(4, removal("R1", "manual")), merged]);
    expect(back.result.outcome).toBe("merged");
    const out = await land([open(), queued(3), moved]);
    expect(out.result).toEqual({ outcome: "not merged", detail: "the merge queue removed it: manual" });
    expect(out.sleeps).toHaveLength(3);
  });

  it("does not take an earlier removal for this one", async () => {
    const earlier = removal("R1", "failed_checks");
    const { result, enqueued, sleeps } = await land([
      open({ removed: earlier }),
      // Just enqueued, but not listed yet.
      open({ removed: earlier }),
      queued(1, earlier),
      merged,
    ]);
    expect(result.outcome).toBe("merged");
    expect(enqueued).toEqual([HEAD]);
    expect(sleeps).toHaveLength(3);
  });

  it("keeps waiting when someone put it back, and while GitHub records the merge", async () => {
    const missed = removal("R1", "manual");
    const { result } = await land([
      open(),
      queued(1),
      queued(1, missed),
      open({ removed: missed }),
      // The queue removes an entry a moment before the pull request reads merged.
      open({ removed: removal("R2", "merged") }),
      merged,
    ]);
    expect(result.outcome).toBe("merged");
  });

  it("waits through an outage and gives up only after a long one", async () => {
    const outage = new Error("HTTP 502");
    const short = await land([open(), ...Array(MAX_UNSEEN_READS - 1).fill(outage), queued(1), outage, merged]);
    expect(short.result.outcome).toBe("merged");
    const long = await land([open(), outage]);
    expect(long.result).toEqual({ outcome: "unknown", detail: "HTTP 502" });
    expect(long.sleeps).toHaveLength(MAX_UNSEEN_READS);
  });

  it("does not wait forever for an entry that never shows, as when the queue is turned off", async () => {
    const { result, sleeps } = await land([open()]);
    expect(result).toEqual({
      outcome: "unknown",
      detail: "the pull request is open, but neither queued nor removed from the queue",
    });
    expect(sleeps).toHaveLength(MAX_UNSEEN_READS);
  });

  it("takes out an entry that keeps conflicting with main, instead of leaving it until the queue reaches it", async () => {
    expect(CONFLICTING_READS).toBe(2);
    const out = await land([open(), queued(6), unmergeable(5), unmergeable(5)]);
    expect(out.result).toEqual({
      outcome: "not merged",
      detail: "it conflicts with main, so it was taken out of the merge queue; merge main into it, then run this again",
    });
    expect(out.takenOut).toEqual(["PR_1"]);
    expect(out.logs).toEqual(["In the merge queue at position 6: awaiting checks", "In the merge queue at position 5: unmergeable"]);
    // One read can catch GitHub between two states.
    const passing = await land([open(), unmergeable(5), queued(4), unmergeable(3), queued(2), merged]);
    expect(passing.result.outcome).toBe("merged");
    expect(passing.takenOut).toEqual([]);
  });

  it("leaves an entry that conflicts only with an entry ahead, for that one may fail", async () => {
    const ahead = await land([open(), unmergeable(4, "MERGEABLE"), unmergeable(4, "MERGEABLE"), unmergeable(3, "UNKNOWN"), queued(2), merged]);
    expect(ahead.result.outcome).toBe("merged");
    expect(ahead.takenOut).toEqual([]);
  });

  it("counts the reads of one entry: out of the queue and back, it starts again", async () => {
    const back = await land([open(), unmergeable(5), open({ removed: removal("R1", "manual") }), unmergeable(9), queued(8), merged]);
    expect(back.result.outcome).toBe("merged");
    expect(back.takenOut).toEqual([]);
  });

  it("keeps waiting when the entry could not be taken out, for the queue gives it back by itself", async () => {
    const { result, takenOut, logs } = await land(
      [open(), unmergeable(2), unmergeable(1), open({ removed: removal("R1", "merge_conflict") })],
      { takeOutFails: true },
    );
    expect(result).toEqual({ outcome: "not merged", detail: "the merge queue removed it: merge_conflict" });
    expect(takenOut).toEqual([]);
    expect(logs).toContain("It could not be taken out of the merge queue: HTTP 502");
  });

  it("links the failed runs of the commit the queue checked", () => {
    const run = (id, conclusion) => ({ status: "completed", conclusion, html_url: `https://github.com/runs/${id}` });
    const routes = [];
    const api = (route) => {
      routes.push(route);
      return { workflow_runs: [run(1, "failure"), run(2, "success"), run(3, "cancelled"), { status: "in_progress" }] };
    };
    const failed = removal("R1", "failed_checks");
    expect(removalReason(api, "hebbianai/dure", failed)).toBe(
      "failed checks https://github.com/runs/1 https://github.com/runs/3",
    );
    expect(routes).toEqual([
      `repos/hebbianai/dure/actions/workflows/public-repository.yml/runs?event=merge_group&head_sha=${"d".repeat(40)}`,
    ]);
    const unreadable = () => {
      throw new Error("HTTP 502");
    };
    expect(removalReason(unreadable, "hebbianai/dure", failed)).toBe("failed checks");
    // A conflict or a manual removal names no commit.
    expect(removalReason(unreadable, "hebbianai/dure", { reason: "merge_conflict", beforeCommit: null })).toBe("merge conflict");
  });
});

describe("going in front of the entries that wait", () => {
  // "1 2 | 3 4": #1 and #2 are being checked, #3 and #4 wait. `on.read(queue, reads)` changes
  // the queue before a read; `move` and `enqueue` replace what GitHub does.
  async function place(number, text, on = {}) {
    const [checked, waiting] = text.split("|").map((part) => part.trim().split(" ").filter(Boolean).map(Number));
    const entry = (state) => (of) => ({ state, number: of, id: `PR_${of}`, headRefOid: HEAD });
    const queue = [...checked.map(entry("AWAITING_CHECKS")), ...waiting.map(entry("QUEUED"))];
    const github = {
      dequeue: ({ number: of }) => queue.splice(queue.findIndex((one) => one.number === of), 1),
      enqueue: ({ number: of }) => queue.push(entry("QUEUED")(of)),
    };
    const moves = [];
    const logs = [];
    let reads = 0;
    await placeNext({
      number,
      readEntries: () => {
        reads += 1;
        on.read?.(queue, reads);
        return queue.map((one) => ({ ...one }));
      },
      moveToEnd: (one) => {
        moves.push(one.number);
        if (on.move) return on.move(one, github);
        github.dequeue(one);
        github.enqueue(one);
      },
      enqueue: (one) => (on.enqueue ?? github.enqueue)(one, github),
      sleep: async () => {},
      log: (line) => logs.push(line),
    });
    const order = (state) => queue.filter((one) => one.state === state).map((one) => one.number).join(" ");
    return { queue: `${order("AWAITING_CHECKS")} | ${order("QUEUED")}`, moves, logs };
  }

  it("moves only entries that wait, and keeps their order", async () => {
    expect(await place(9, "1 2 3 | 4 5 6 9")).toEqual({ queue: "1 2 3 | 9 4 5 6", moves: [4, 5, 6], logs: [] });
    expect(await place(9, "1 2 3 | 4 5 9 6 7")).toEqual({ queue: "1 2 3 | 9 4 5 6 7", moves: [4, 5, 6, 7], logs: [] });
    const arrives = (queue, reads) => {
      if (reads === 3) queue.push({ state: "QUEUED", number: 6, id: "PR_6", headRefOid: HEAD });
    };
    expect((await place(9, "1 | 4 5 9", { read: arrives })).queue).toBe("1 | 9 4 5 6");
  });

  it("moves nothing when nothing waits in front of it", async () => {
    for (const text of ["1 2 | 9", "1 2 | 9 3", "1 9 | 3 4", "9 |"]) expect((await place(9, text)).moves).toEqual([]);
  });

  it("leaves alone what starts to be checked, or leaves the queue, in the meantime", async () => {
    const starts = (of) => (queue, reads) => {
      if (reads === 2) queue.find((one) => one.number === of).state = "AWAITING_CHECKS";
    };
    expect(await place(9, "1 2 | 4 5 9", { read: starts(4) })).toEqual({ queue: "1 2 4 | 9 5", moves: [5], logs: [] });
    expect(await place(9, "1 2 | 4 5 9", { read: starts(9) })).toEqual({ queue: "1 2 9 | 4 5", moves: [], logs: [] });
    const leaves = (queue, reads) => {
      if (reads === 2) queue.splice(2, 1);
    };
    expect(await place(9, "1 2 | 4 5 9", { read: leaves })).toEqual({ queue: "1 2 | 9 5", moves: [5], logs: [] });
  });

  it("puts back an entry that a failed request took out, or names it", async () => {
    const half = (one, github) => {
      github.dequeue(one);
      throw new Error("HTTP 502");
    };
    expect(await place(9, "1 | 4 9", { move: half })).toEqual({ queue: "1 | 9 4", moves: [4], logs: [] });
    const untouched = () => {
      throw new Error("HTTP 502");
    };
    expect((await place(9, "1 | 4 9", { move: untouched })).queue).toBe("1 | 4 9");
    let tries = 0;
    const refused = () => {
      tries += 1;
      throw new Error("Pull request has merge conflicts");
    };
    const lost = await place(9, "1 | 4 9", { move: half, enqueue: refused });
    expect(lost.logs).toEqual(["#4 may be out of the merge queue, add it again: Pull request has merge conflicts"]);
    expect(tries).toBe(MAX_TRIES);
  });

  it("waits a moment for its own entry to show", async () => {
    const shows = (queue, reads) => {
      if (reads === 3) queue.push({ state: "QUEUED", number: 9, id: "PR_9", headRefOid: HEAD });
    };
    expect((await place(9, "1 | 4", { read: shows })).queue).toBe("1 | 9 4");
    await expect(place(9, "1 | 4")).rejects.toThrow("#9 is not in the queue");
  });

  it("still waits for the pull request when it can't be moved", async () => {
    const logs = [];
    const readings = [open(), queued(5), merged];
    const result = await mergeThroughQueue({
      read: () => readings.shift(),
      enqueue: () => {},
      place: async () => {
        throw new Error("HTTP 502");
      },
      describeRemoval: ({ reason }) => reason,
      sleep: async () => {},
      log: (line) => logs.push(line),
    });
    expect(result.outcome).toBe("merged");
    expect(logs[0]).toBe("It could not be placed next in line: HTTP 502");
  });
});

describe("the command", () => {
  const script = fileURLToPath(new URL("./enqueue-pull-request.mjs", import.meta.url));
  const directories = [];
  afterEach(() => {
    for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true });
  });
  // Runs it with a `gh` that answers the pull request query and the mutation.
  const command = (args, { pull, entries = [], mutation = { output: "{}", status: 0 } }) => {
    const bin = mkdtempSync(join(tmpdir(), "dure-enqueue-"));
    directories.push(bin);
    writeFileSync(join(bin, "pull.json"), JSON.stringify({ data: { repository: { pullRequest: pull } } }));
    const mergeQueue = { entries: { nodes: entries } };
    writeFileSync(join(bin, "entries.json"), JSON.stringify({ data: { repository: { mergeQueue } } }));
    writeFileSync(join(bin, "mutation.json"), mutation.output);
    writeFileSync(
      join(bin, "gh"),
      `#!/bin/sh
printf '%s\\n' "$@" >> "${bin}/args"
case "$4" in
  *dequeuePullRequest*) kill "$PPID" ;;
  *enqueuePullRequest*) cat "${bin}/mutation.json"; exit ${mutation.status} ;;
  *"entries("*) cat "${bin}/entries.json" ;;
  *) cat "${bin}/pull.json" ;;
esac
`,
      { mode: 0o755 },
    );
    const result = spawnSync(process.execPath, [script, ...args], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    return { ...result, args: () => readFileSync(join(bin, "args"), "utf8") };
  };

  it("exits by outcome with one final line", () => {
    const done = command(["1598"], { pull: merged });
    expect(done.stdout).toBe(`merged: ${MERGED}\n`);
    expect(done.status, done.stderr).toBe(0);
    expect(done.args()).toContain("-f\nowner=hebbianai\n-f\nname=dure\n-F\nnumber=1598\n");
    const direct = command(["1598"], { pull: open({ isMergeQueueEnabled: false }) });
    expect(direct.stdout).toBe("no merge queue: the base branch takes merges directly\n");
    expect(direct.status).toBe(3);
  });

  it("passes on GitHub's own reason for a refusal", () => {
    const refused = command(["1598"], {
      pull: open(),
      mutation: { output: JSON.stringify({ data: null, errors: [{ message: "Required status check is failing" }] }), status: 1 },
    });
    expect(refused.stdout).toBe("not merged: it could not be added to the merge queue: Required status check is failing\n");
    expect(refused.status).toBe(1);
    // The head it read is the only one the queue may take.
    expect(refused.args()).toMatch(/enqueuePullRequest\(input: \{ pullRequestId: \$id, expectedHeadOid: \$head \}\)/);
    expect(refused.args()).toContain(`-f\nid=PR_1\n-f\nhead=${HEAD}\n`);
  });

  it("moves a waiting entry to the end in one request with --next", () => {
    const entry = (state, number) => ({ state, pullRequest: { id: `PR_${number}`, number, headRefOid: HEAD } });
    const entries = [entry("AWAITING_CHECKS", 1), entry("QUEUED", 4), entry("QUEUED", 1598)];
    // The fake gh ends the command there, before its first wait of a minute.
    const moved = command(["1598", "--next"], { pull: queued(3), entries });
    expect(moved.signal, moved.stderr).toBe("SIGTERM");
    const request = moved.args().slice(moved.args().lastIndexOf("graphql"));
    expect(request).toMatch(/dequeuePullRequest\(input: \{ id: \$id \}\)[^]*enqueuePullRequest\(/);
    expect(request).toContain(`-f\nid=PR_4\n-f\nhead=${HEAD}\n`);
  });

  it("separates a wrong call or an unreadable pull request from a refusal", () => {
    expect(command([], { pull: merged }).status).toBe(2);
    expect(command(["1598", "--admin"], { pull: merged }).status).toBe(2);
    expect(command(["1598", "--next", "--admin"], { pull: merged }).status).toBe(2);
    const missing = command(["1598"], { pull: null });
    expect(missing.stderr).toBe("pull request #1598 is unreadable\n");
    expect(missing.status).toBe(2);
  });
});
