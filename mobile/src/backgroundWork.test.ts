import { describe, expect, it } from "vitest";
import {
  type BackgroundWorkAnswer,
  type BackgroundWorkItem,
  backgroundWorkView,
} from "./backgroundWork";
import { t } from "./i18n";
import { relativeTime } from "./relativeTime";

const NOW = 1_793_600_000_000;
const MINUTE = 60_000;

function listed(
  items: BackgroundWorkItem[],
  counts: Partial<NonNullable<BackgroundWorkAnswer["counts"]>> = {},
  ended?: BackgroundWorkItem[],
): BackgroundWorkAnswer {
  return {
    hub_conversation_version: 1,
    outcome: "listed",
    items,
    ...(ended ? { ended } : {}),
    counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0, ...counts },
  };
}

const ended = (id: string, outcome: string, endedUnixMs: number): BackgroundWorkItem => ({
  id,
  kind: "subagent",
  label: `Task ${id}`,
  started_unix_ms: NOW - 10 * MINUTE,
  end: { outcome, ended_unix_ms: endedUnixMs },
});

describe("backgroundWorkView", () => {
  it("shows nothing when nothing runs or the computer refused", () => {
    expect(backgroundWorkView(listed([], {}, [ended("a1", "failed", NOW)]), NOW)).toBeNull();
    expect(
      backgroundWorkView(
        { hub_conversation_version: 1, outcome: "refused", code: "unavailable" },
        NOW,
      ),
    ).toBeNull();
  });

  it("lists what runs, then what ended beside it, as the desktop's Work detail does", () => {
    const view = backgroundWorkView(
      listed(
        [
          {
            id: "a2",
            kind: "subagent",
            label: "Port the parser",
            started_unix_ms: NOW - 10 * MINUTE,
            last_activity_unix_ms: NOW - 2 * MINUTE,
          },
          { id: "b1", kind: "shell", started_unix_ms: NOW - 4 * MINUTE },
        ],
        { subagents: 1, shells: 1 },
        [
          ended("a3", "failed", NOW - 3 * MINUTE),
          ended("a4", "stopped", NOW - 5 * MINUTE),
          ended("a5", "completed", NOW - 6 * MINUTE),
        ],
      ),
      NOW,
    );
    const ago = (minutes: number) => relativeTime(NOW - minutes * MINUTE, NOW);
    expect(view?.rows.map((row) => [row.key, row.status, row.label, row.kind, row.when])).toEqual([
      ["subagent:a2", "running", "Port the parser", t("chat.backgroundWork.kind.subagent"), t("chat.backgroundWork.activeAgo", { age: ago(2) })],
      ["shell:b1", "running", t("chat.backgroundWork.kind.shell"), t("chat.backgroundWork.kind.shell"), t("chat.backgroundWork.runningFor", { elapsed: "4 min" })],
      ["subagent:a3", "failed", "Task a3", t("chat.backgroundWork.kind.subagent"), t("chat.backgroundWork.failedAgo", { age: ago(3) })],
      ["subagent:a4", "stopped", "Task a4", t("chat.backgroundWork.kind.subagent"), t("chat.backgroundWork.stoppedAgo", { age: ago(5) })],
      ["subagent:a5", "completed", "Task a5", t("chat.backgroundWork.kind.subagent"), t("chat.backgroundWork.doneAgo", { age: ago(6) })],
    ]);
    expect(view?.summary).toBe(
      [
        t("chat.backgroundWork.running", { n: 2 }),
        t("chat.backgroundWork.failed", { n: 1 }),
        t("chat.backgroundWork.stopped", { n: 1 }),
        t("chat.backgroundWork.done", { n: 1 }),
      ].join(" · "),
    );
  });

  it("reads an older computer's answer as running work only", () => {
    const view = backgroundWorkView(
      listed([{ id: "s", kind: "shell", started_unix_ms: NOW - 45_000 }], { shells: 1 }),
      NOW,
    );
    expect(view?.summary).toBe(t("chat.backgroundWork.running", { n: 1 }));
    expect(view?.rows.map((row) => row.when)).toEqual([
      t("chat.backgroundWork.runningFor", { elapsed: "45 sec" }),
    ]);
  });

  it("names a kind a newer computer sent neutrally and leaves out an outcome it cannot name", () => {
    const view = backgroundWorkView(
      listed([{ id: "c", kind: "cron", started_unix_ms: NOW }], { shells: 1 }, [
        ended("x", "timed_out", NOW),
      ]),
      NOW,
    );
    expect(view?.rows.map((row) => row.label)).toEqual([t("chat.backgroundWork.kind.other")]);
  });

  it("counts the running items a truncated answer left out", () => {
    const items: BackgroundWorkItem[] = [{ id: "a", kind: "shell", started_unix_ms: NOW }];
    expect(backgroundWorkView(listed(items, { shells: 70 }), NOW)?.hidden).toBe(69);
    expect(backgroundWorkView(listed(items, { shells: 1 }), NOW)?.hidden).toBe(0);
  });
});
