import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { MAX_UNSEEN_READS, mergeThroughQueue, POLL_MS, removalReason } from "./enqueue-pull-request.mjs";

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
const merged = open({ state: "MERGED", mergeCommit: { oid: MERGED } });

// Each read takes the next reading; an Error is thrown, and the last one repeats.
async function land(readings, { refuse = null } = {}) {
  const calls = { enqueued: [], sleeps: [], logs: [], reads: 0 };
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

describe("the command", () => {
  const script = fileURLToPath(new URL("./enqueue-pull-request.mjs", import.meta.url));
  const directories = [];
  afterEach(() => {
    for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true });
  });
  // Runs it with a `gh` that answers the pull request query and the mutation.
  const command = (args, { pull, mutation = { output: "{}", status: 0 } }) => {
    const bin = mkdtempSync(join(tmpdir(), "dure-enqueue-"));
    directories.push(bin);
    writeFileSync(join(bin, "pull.json"), JSON.stringify({ data: { repository: { pullRequest: pull } } }));
    writeFileSync(join(bin, "mutation.json"), mutation.output);
    writeFileSync(
      join(bin, "gh"),
      `#!/bin/sh
printf '%s\\n' "$@" >> "${bin}/args"
case "$4" in
  *enqueuePullRequest*) cat "${bin}/mutation.json"; exit ${mutation.status} ;;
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

  it("separates a wrong call or an unreadable pull request from a refusal", () => {
    expect(command([], { pull: merged }).status).toBe(2);
    expect(command(["1598", "--admin"], { pull: merged }).status).toBe(2);
    const missing = command(["1598"], { pull: null });
    expect(missing.stderr).toBe("pull request #1598 is unreadable\n");
    expect(missing.status).toBe(2);
  });
});
