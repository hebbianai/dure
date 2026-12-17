import { describe, expect, it } from "vitest";
import { withFolderQuestions } from "../cli/lib/session-query-collector.mjs";
import { formatAllBackendsSessionQuery } from "../cli/lib/session-query-all-backends.mjs";
import { formatSessionQuery } from "../cli/lib/session-query.mjs";
import { succeededNativeReceipt, trustGatedNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const ACTIVITY = 8;

/** The row of a real Claude 2.1.347 at its folder question (observed with
 * Hmux 0.2.136): only the process spoke for it so far. */
function waitingRow(overrides = {}) {
  const { state = {}, ...row } = overrides;
  return {
    sessionId: "session-1", workspaceId: "workspace-1", cwd: "/repo",
    provider: { id: "claude", pid: 202 },
    liveness: { state: "alive", observedAtMs: 1 },
    heldPrompts: null, failure: null, recoveryWaits: [],
    clientProjection: { state: "current", agents: [{ id: "agent-1", name: "worker-1", accountReference: null }] },
    runtime: {
      conversationIdentity: null,
      agentRuntimeState: { lifecycle: "running", activity: "waiting", attention: "input_required",
        turnCompletedCount: "0", source: "process_lifecycle", ...state },
    },
    ...row,
  };
}

const listing = (sessions, source = { kind: "local_hmux" }) => ({
  kind: "dure.sessions.list", sessions, source, truncation: { items: false, omittedCount: 0 }, aliveComplete: true,
});

function backend(receipt = trustGatedNativeReceipt()) {
  const operations = [];
  return {
    operations,
    backend: { profile: { id: "local", transport: { kind: "local" } } },
    requestBackend: async (_profile, { operation, body }) => {
      operations.push(operation);
      if (operation === "agent_spawn.status") {
        expect(body.operationId).toBe(receipt.operationId);
        return { backend: { id: "backend", generation: "g", capabilities: [] }, result: { schemaVersion: 1, receipt } };
      }
      return { result: { schemaVersion: 1, nextCursor: null, runs: [{ agentId: body.selector, operationId: receipt.operationId,
        name: "worker-1", providerId: "claude", workspaceId: "workspace-1", projectId: "project-1", launchState: receipt.state,
        createdAtMs: 1, updatedAtMs: 2 }] } };
    },
  };
}

async function list(sessions, { requestBackend, ...query }, source) {
  return withFolderQuestions(async () => listing(sessions, source))({ ...query, requestBackend });
}

const activities = (report) => formatSessionQuery(report).split("\n").slice(1, 1 + report.sessions.length)
  .map((line) => line.split("\t")[ACTIVITY]);

describe("dure ls says that an Agent stands at its folder question", () => {
  it("shows the folder question and says once what a person does", async () => {
    const fixture = backend();
    const report = await list([waitingRow()], fixture);

    expect(report.sessions[0].folderQuestion).toEqual({ agentId: "agent-1", name: "worker-1" });
    expect(activities(report)).toEqual(["folder_question"]);
    expect(formatSessionQuery(report).split("\n").slice(2)).toEqual([
      "worker-1 is waiting at the folder question. A person answers it in the agent's pane " +
        "(dure runs open agent-1 --space SPACE).",
    ]);
  });

  it("names the backend it read", async () => {
    const report = await list([waitingRow()], backend(), { kind: "backend", profileId: "devbox" });
    expect(formatSessionQuery(report).split("\n").at(-1)).toContain("dure runs open agent-1 --space SPACE --backend devbox");

    const merged = formatAllBackendsSessionQuery({ backends: [],
      sessions: report.sessions.map((session) => ({ ...session, backendProfileId: "other" })) });
    expect(merged).toContain("folder_question");
    expect(merged).toContain("--backend other");
  });

  it("names the question of a Run without a brief, which succeeded at its launch", async () => {
    const succeeded = succeededNativeReceipt();
    succeeded.completed[1].evidence.startup_gate = { kind: "workspace_trust", launch_prompt_carried: false };
    expect(succeeded.state).toBe("succeeded");
    expect(activities(await list([waitingRow()], backend(succeeded)))).toEqual(["folder_question"]);
  });

  it("asks nothing about a row that is past its first question, or at another one", async () => {
    const fixture = backend();
    const rows = [
      waitingRow({ state: { attention: "none" } }),
      waitingRow({ state: { attention: "approval_required" } }),
      waitingRow({ state: { startupGate: "login" } }),
      // It asks a person something in its first turn, after the folder question.
      waitingRow({ state: { source: "provider_event" } }),
      waitingRow({ liveness: { state: "exited", observedAtMs: 1 } }),
      waitingRow({ clientProjection: { state: "absent", agents: [] } }),
    ];
    const report = await list(rows, fixture);
    expect(fixture.operations).toEqual([]);
    expect(report.sessions.map((session) => session.folderQuestion)).toEqual(rows.map(() => null));
  });

  it("stays input_required at another first-run question and when the backend cannot say", async () => {
    const codeMode = trustGatedNativeReceipt();
    codeMode.completed[1].evidence.startup_gate.kind = "code_mode";
    codeMode.recovery.error_code = "agent_spawn_prompt_behind_code_mode";
    const plain = trustGatedNativeReceipt();
    delete plain.completed[1].evidence.startup_gate;
    plain.recovery.error_code = "agent_spawn_prompt_held";
    for (const query of [
      backend(codeMode),
      backend(plain),
      { ...backend(), requestBackend: async () => { throw new Error("unreachable"); } },
      { backend: { error: new Error("unresolved") }, requestBackend: async () => { throw new Error("must not ask"); } },
    ]) {
      const report = await list([waitingRow()], query);
      expect(report.sessions[0].folderQuestion).toBeNull();
      expect(activities(report)).toEqual(["input_required"]);
    }
  });
});
