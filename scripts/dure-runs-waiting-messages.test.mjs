import { describe, expect, it } from "vitest";
import { formatWaitingMessages, readWaitingMessages } from "../cli/lib/agent-waiting-messages.mjs";
import { collectRunsCommand, formatRunsCommand } from "../cli/lib/runs-command.mjs";

const AT = Date.UTC(2026, 11, 26);
const CAPABILITY = "agent_runtime.load.v1";
const load = (messages) => ({ heldUpSeconds: 0, todayCompactionCount: 0, todayHeldUpSeconds: 0, untilMs: 0, messages });

describe("dure runs show says what waits behind a handover (#4782)", () => {
  const run = { operationId: "spawn-1", agentId: "agent-1", name: "worker", providerId: "claude", workspaceId: "w",
    projectId: "p", launchState: "succeeded", createdAtMs: AT, updatedAtMs: AT };
  const show = async (capabilities, messages) => {
    const operations = [];
    const report = await collectRunsCommand({ opts: { rest: ["show", "worker"] },
      resolveBackend: async () => ({ profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } }),
      requestBackend: async (_profile, { operation, body }) => {
        operations.push(operation);
        switch (operation) {
          case "agent_spawn.list": return { result: { schemaVersion: 1, runs: [run], nextCursor: null } };
          case "agent_runtime.projection.inspect":
            return { result: { schemaVersion: 1, state: "unmanaged", agentId: "agent-1" } };
          case CAPABILITY:
            expect(body).toEqual({ schemaVersion: 1, agentId: "agent-1", dayStartMs: new Date().setHours(0, 0, 0, 0) });
            return { result: { schemaVersion: 1, load: load(messages) } };
          default: throw new Error(`Unexpected operation ${operation}`);
        }
      } });
    expect(report.ok, JSON.stringify(report)).toBe(true);
    return { report, operations, text: formatRunsCommand(report) };
  };

  it("counts them, and never prints a message", async () => {
    const { report, text } = await show([CAPABILITY], { waiting: 2,
      unconfirmed: { count: 1, episode: "message-1", state: "uncertain", text: "a private note" } });
    expect(report.waitingMessages).toEqual({ waiting: 2, unconfirmed: { count: 1, state: "uncertain" } });
    expect(text).toContain("Messages: 2 are waiting for this Agent.");
    expect(text).toContain("Messages: 1 may not have arrived.");
    expect(JSON.stringify(report) + text).not.toContain("private note");
  });

  it("says nothing when nothing waits, or from a backend that can't tell", async () => {
    for (const messages of [undefined, "future", {}, { waiting: 0 }]) {
      const none = await show([CAPABILITY], messages);
      expect(none.report).not.toHaveProperty("waitingMessages");
      expect(none.text).not.toContain("Messages:");
    }
    const older = await show([], { waiting: 2 });
    expect(older.operations).not.toContain(CAPABILITY);
    expect(older.text).not.toContain("Messages:");
  });

  it("names messages of the earlier conversation, and one that waits", () => {
    expect(formatWaitingMessages({ waiting: 1, unconfirmed: { count: 3, state: "other_conversation" } })).toEqual([
      "Messages: 1 is waiting for this Agent.",
      "Messages: 3 need a person. The first one for the earlier conversation wasn't sent. Read, send or hide them above the message box in Dure.",
    ]);
  });

  it("says nothing when the request fails", async () => {
    const backend = { profile: { id: "local", expected: { capabilities: [CAPABILITY] } } };
    expect(await readWaitingMessages(backend, "agent-1", { requestBackend: async () => { throw new Error("gone"); } })).toEqual({});
  });
});
