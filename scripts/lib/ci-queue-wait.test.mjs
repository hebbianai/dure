import { describe, expect, it } from "vitest";
import {
  formatDuration,
  queueWaitByRunnerClass,
  queueWaitSection,
  runnerClass,
} from "./ci-queue-wait.mjs";

const at = (minutes, seconds = 0) => new Date(Date.UTC(2026, 10, 29, 0, minutes, seconds)).toISOString();
const job = (labels, queued, started, overrides = {}) => ({
  labels,
  created_at: queued,
  started_at: started,
  status: "completed",
  conclusion: "success",
  ...overrides,
});

describe("CI queue wait", () => {
  it("formats waits from seconds to hours", () => {
    expect(formatDuration(0)).toBe("0s");
    expect(formatDuration(59_400)).toBe("59s");
    expect(formatDuration(61_000)).toBe("1m 01s");
    expect(formatDuration(3 * 3_600_000 + 5 * 60_000)).toBe("3h 05m");
  });

  it("names a runner class by the labels the job asked for", () => {
    expect(runnerClass({ labels: ["macos-15"] })).toBe("macos-15");
    expect(runnerClass({ labels: ["self-hosted", "macOS", "ARM64"] })).toBe("self-hosted, macOS, ARM64");
    expect(runnerClass({ labels: [] })).toBe("unlabelled");
  });

  it("totals each runner class, longest wait first, counting jobs still in the queue", () => {
    const now = Date.parse(at(50));
    const classes = queueWaitByRunnerClass(
      [
        job(["ubuntu-24.04"], at(0), at(0, 4)),
        job(["ubuntu-24.04"], at(1), at(1, 6)),
        job(["macos-15"], at(0), at(40)),
        job(["macos-15"], at(10), null, { status: "queued", conclusion: null, started_at: null }),
        job(["windows-2025"], at(0), at(0), { conclusion: "skipped" }),
        // Kept from an earlier attempt: it started before its listed queue time.
        job(["ubuntu-24.04"], at(30), at(2)),
      ],
      now,
    );
    expect(classes).toEqual([
      { runnerClass: "macos-15", jobs: 2, longestMs: 40 * 60_000, totalMs: 80 * 60_000, waiting: 1 },
      { runnerClass: "ubuntu-24.04", jobs: 2, longestMs: 6_000, totalMs: 10_000, waiting: 0 },
    ]);
  });

  it("renders a run's start delay and its runner classes as Markdown", () => {
    const section = queueWaitSection({
      title: "Public CI run 7",
      run: { created_at: at(0), run_started_at: at(62), run_attempt: 1 },
      jobs: [job(["macos-15"], at(62), at(90)), job(["macos-15"], at(62), null, { status: "queued" })],
      nowMs: Date.parse(at(182)),
    });
    expect(section).toBe(
      [
        "#### Public CI run 7",
        "",
        "Run start delay: 1h 02m.",
        "",
        "| Runner class | Jobs | Longest wait | Total wait |",
        "| --- | ---: | ---: | ---: |",
        "| macos-15 | 2 | 2h 00m (1 still waiting) | 2h 28m |",
        "",
      ].join("\n"),
    );
  });

  it("does not report a rerun's start delay, which counts earlier attempts", () => {
    const section = queueWaitSection({
      title: "Release run 8",
      run: { created_at: at(0), run_started_at: at(19), run_attempt: 3 },
      jobs: [],
      nowMs: Date.parse(at(20)),
    });
    expect(section).not.toContain("start delay");
    expect(section).toContain("Attempt 3: only jobs queued by this attempt are measured.");
    expect(section).toContain("No job reached a runner queue.");
  });
});
