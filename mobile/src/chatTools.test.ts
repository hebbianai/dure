import { describe, expect, it } from "vitest";
import { callsAfterDropping, gatherToolRuns, isToolRun, toolLabel, toolRunLine, toolStateKey } from "./chatTools";

const call = (name: string, state: string, key = `${name}-${state}`) => ({ key, name, state });

describe("a run's line", () => {
  it("names the call running now, the newest one that is", () => {
    expect(toolRunLine([call("Read", "completed"), call("Bash", "running"), call("Grep", "running")])).toEqual({
      kind: "call",
      label: "Grep",
      running: true,
      failed: 0,
    });
  });

  it("names a run's one call by the desktop's verb for it", () => {
    expect(toolRunLine([call("commandExecution", "failed")])).toEqual({
      kind: "call",
      label: "Shell",
      running: false,
      failed: 1,
    });
    expect(toolLabel("mcp__browser__click")).toBe("click");
  });

  it("counts each call of a settled run by kind, as the phone never sees which file a call read", () => {
    expect(
      toolRunLine([
        call("Read", "completed"),
        call("Read", "completed"),
        call("Edit", "completed"),
        call("Bash", "failed"),
        call("TodoWrite", "canceled"),
      ]),
    ).toEqual({
      kind: "summary",
      parts: [
        { category: "read", count: 2 },
        { category: "edit", count: 1 },
        { category: "run", count: 1 },
        { category: "other", count: 1 },
      ],
      failed: 1,
    });
  });

  it("labels each state, and one it cannot read as unknown", () => {
    expect(["running", "completed", "failed", "canceled", "paused"].map(toolStateKey)).toEqual([
      "chat.tools.state.running",
      "chat.tools.state.completed",
      "chat.tools.state.failed",
      "chat.tools.state.canceled",
      "chat.tools.state.unknown",
    ]);
  });
});

describe("runs among a chat's rows", () => {
  it("gathers each run of consecutive calls into one", () => {
    const items = ["ask", call("Read", "completed"), call("Bash", "completed"), "answer", call("Edit", "running")];
    const lines = gatherToolRuns(items, (item) => (typeof item === "string" ? undefined : item));
    expect(lines.map((line) => (isToolRun(line) ? line.calls.map(({ name }) => name) : line))).toEqual([
      "ask",
      ["Read", "Bash"],
      "answer",
      ["Edit"],
    ]);
  });

  it("drops the calls of the entries that leave, placing the rest among those that stay", () => {
    const placed = (afterEntries: number, callId: string) => ({
      afterEntries,
      callId,
      name: "Bash",
      state: "completed" as const,
      input: null,
    });
    const calls = [placed(0, "before"), placed(2, "after-second"), placed(3, "after-third")];
    expect(callsAfterDropping(calls, 0)).toBe(calls);
    expect(callsAfterDropping(calls, 2)).toEqual([placed(1, "after-third")]);
  });
});
