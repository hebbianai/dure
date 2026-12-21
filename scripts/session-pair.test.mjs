import { describe, expect, it, vi } from "vitest";
import { sessionPairOptions, wholeSessionPair } from "../cli/lib/session-pair.mjs";

// Sessions and workspaces as `dure ls` shows them, by the beginning of each ID
// (#2924): scripts pass a row's two cells on as `<session> --workspace <id>`.
const part = (head) => head.padEnd(32, "0");
const row = (sessionId, workspaceId) => ({ sessionId, workspaceId });
const run = row(`session-${part("970661a0")}`, `workspace-${part("970661a0")}`);
const shell = row(`managed_shell_${part("12345678")}`, "dure-local-shells-v1");
const twin = row(`session-${part("970661ff")}`, `workspace-${part("970661ff")}`);
const census = (rows, { complete = true } = {}) => vi.fn(async (keep) =>
  ({ kind: "dure.sessions.list", inventoryComplete: complete, sessions: rows.filter(keep) }));

describe("a Session and workspace typed as dure ls shows them", () => {
  it("selects the one Session both beginnings fit, and either one typed whole", async () => {
    const list = census([run, shell, twin]);
    expect(await wholeSessionPair({ sessionId: "970661a0", workspaceId: "970661a0", list })).toEqual(run);
    expect(await wholeSessionPair({ sessionId: "970661a0", workspaceId: run.workspaceId, list })).toEqual(run);
    expect(await wholeSessionPair({ sessionId: run.sessionId, workspaceId: "970661a0", list })).toEqual(run);
    expect(await wholeSessionPair({ sessionId: "12345678", workspaceId: "dure-local-shells-v1", list })).toEqual(shell);
    expect(await wholeSessionPair({ sessionId: "session-970661a", workspaceId: "workspace-970661", list }))
      .toEqual(run);
  });

  it("reads no census for whole IDs, nor for a Session alone where the command needs a workspace", async () => {
    const list = census([run]);
    expect(await wholeSessionPair({ sessionId: run.sessionId, workspaceId: run.workspaceId, list })).toEqual(run);
    expect(await wholeSessionPair({ sessionId: "970661a0", list })).toEqual({ sessionId: "970661a0" });
    expect(list).not.toHaveBeenCalled();
    expect(await wholeSessionPair({ sessionId: "970661a0", alone: true, list })).toEqual(run);
  });

  it("refuses a beginning that fits several, naming each whole, as --json carries the message too", async () => {
    const { error } = await wholeSessionPair({ sessionId: "970661", workspaceId: "970661", list: census([run, twin]) });
    expect(error.message.split("\n")).toEqual([
      "2 Sessions match 970661 --workspace 970661. Retry with one of them:",
      `  ${run.sessionId} --workspace ${run.workspaceId}`,
      `  ${twin.sessionId} --workspace ${twin.workspaceId}`,
    ]);
    const more = await wholeSessionPair({ sessionId: "970661a0", workspaceId: "970661a0",
      list: census([run], { complete: false }) });
    expect(more.error.message).toMatch(/^More than 1 Sessions match/);
  });

  it("selects a workspace by its beginning for an Agent in it, and refuses one that fits several", async () => {
    const list = census([run, shell, twin]);
    expect(await wholeSessionPair({ sessionId: "worker", workspaceId: "970661a0", list }))
      .toEqual({ sessionId: "worker", workspaceId: run.workspaceId });
    expect(await wholeSessionPair({ workspaceId: "970661a0", list })).toEqual({ workspaceId: run.workspaceId });
    const { error } = await wholeSessionPair({ workspaceId: "970661", list });
    expect(error.message.split("\n")).toEqual([
      "2 workspaces match --workspace 970661. Retry with one of them:",
      `  --workspace ${run.workspaceId}`, `  --workspace ${twin.workspaceId}`,
    ]);
  });

  it("makes a listed Agent's Session whole, and refuses a beginning that also fits a listed Agent elsewhere", async () => {
    const registry = { agents: [{ id: `agent-${part("970661a0")}`, name: "builder", sessionId: run.sessionId }] };
    expect(await wholeSessionPair({ sessionId: "970661a0", workspaceId: "970661a0", registry, list: census([run]) }))
      .toEqual(run);
    expect(await wholeSessionPair({ sessionId: "970661a0", alone: true, registry, list: census([run]) })).toEqual(run);
    // A Chat runtime's Agent has no Session in the census.
    const chat = { id: `agent-${part("12345678")}`, name: "chat", sessionId: `claude-chat-${part("12345678").slice(0, 24)}` };
    const { error } = await wholeSessionPair({ sessionId: "123456", alone: true, registry: { agents: [chat] },
      list: census([run, shell]) });
    expect(error.message.split("\n")).toEqual([
      "2 Sessions match 123456. Retry with one of them:",
      `  ${shell.sessionId} --workspace ${shell.workspaceId}`, `  ${chat.id}`,
    ]);
  });

  it("keeps what nothing fits, and what a name in the app's list selects by itself", async () => {
    const list = census([run, shell]);
    expect(await wholeSessionPair({ sessionId: "abcdef12", workspaceId: "abcdef12", list }))
      .toEqual({ sessionId: "abcdef12", workspaceId: "abcdef12" });
    const registry = { agents: [{ id: "agent-x", name: "970661a0", sessionId: "session-x" }] };
    expect(await wholeSessionPair({ sessionId: "970661a0", workspaceId: run.workspaceId, registry, list }))
      .toEqual({ sessionId: "970661a0", workspaceId: run.workspaceId });
    const failed = vi.fn(async () => ({ kind: "dure.sessions.error" }));
    expect(await wholeSessionPair({ sessionId: "970661a0", workspaceId: "970661a0", list: failed }))
      .toEqual({ sessionId: "970661a0", workspaceId: "970661a0" });
  });
});

// Transcript selects an Agent, and an Agent's workspace may have no live
// Session: its own selection takes the beginning, among the Agents'
// workspaces, and refuses one that fits several (#2924).
describe("transcript --workspace", () => {
  it("is left to transcript's Agent selection, with no census read", async () => {
    const context = vi.fn();
    const opts = { rest: ["worker"], workspace: "5e5e5e" };
    expect(await sessionPairOptions("transcript", opts, context, () => { throw new Error("refused"); })).toBe(opts);
    expect(context).not.toHaveBeenCalled();
  });
});
