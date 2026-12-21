import { describe, expect, it } from "vitest";
import { withFolderQuestions } from "../cli/lib/session-query-collector.mjs";
import { formatAllBackendsSessionQuery } from "../cli/lib/session-query-all-backends.mjs";
import { formatSessionQuery } from "../cli/lib/session-query.mjs";
import { succeededNativeReceipt, trustGatedNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { shortId } from "../cli/lib/short-id.mjs";

const ACTIVITY = 8;

/** The record of a Run whose brief the Host holds behind the question. */
function gatedReceipt() {
  const receipt = trustGatedNativeReceipt();
  receipt.completed[1].evidence.startup_gate.launch_prompt_carried = false;
  return receipt;
}
const LAUNCHED = gatedReceipt().completed[1].evidence.session;

/** The row of a real Claude 2.1.347 at its folder question (observed with
 * Hmux 0.2.136), in the Session that record launched. */
function waitingRow(overrides = {}) {
  const { state = {}, generation = {}, ...row } = overrides;
  return {
    sessionId: LAUNCHED.sessionId, workspaceId: LAUNCHED.workspaceId, cwd: "/repo",
    provider: { id: "claude", pid: 202 },
    liveness: { state: "alive", observedAtMs: 1 },
    heldPrompts: null, failure: null, recoveryWaits: [],
    clientProjection: { state: "current", agents: [{ id: "agent-1", name: "worker-1", accountReference: null }] },
    runtime: {
      generation: { ...LAUNCHED, ...generation },
      conversationIdentity: null,
      agentRuntimeState: { lifecycle: "running", activity: "waiting", attention: "input_required",
        turnCompletedCount: "0", source: "process_lifecycle", inputReason: "terminal_dialog", ...state },
    },
    ...row,
  };
}

const listing = (sessions, source = { kind: "local_hmux" }) => ({
  kind: "dure.sessions.list", sessions, source, truncation: { items: false, omittedCount: 0 }, aliveComplete: true,
});

function backend(receipt = gatedReceipt()) {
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

    expect(report.sessions[0].folderQuestion).toEqual({ agentId: "agent-1", name: "worker-1", backendProfileId: "local" });
    expect(activities(report)).toEqual(["folder_question"]);
    expect(formatSessionQuery(report).split("\n").slice(2)).toEqual([
      "worker-1 is waiting at the folder question, which only a person answers. Show it to them with " +
        // By the beginnings that attach takes, as the table shows them (#2924).
        `dure attach ${shortId(LAUNCHED.sessionId)} --workspace ${shortId(LAUNCHED.workspaceId)} --backend local in a terminal, or ` +
        "dure runs open agent-1 --space SPACE --backend local in the app.",
    ]);
  });

  it("names the Session as the table beside it does, which counts the listed Agents' IDs (#2924)", async () => {
    const report = await list([waitingRow()], backend());
    const other = { ...waitingRow({ sessionId: `session-${"f".repeat(32)}` }), folderQuestion: null,
      clientProjection: { state: "current", agents: [{ id: `agent-01234567${"f".repeat(24)}`, name: "other", accountReference: null }] } };
    const text = formatSessionQuery({ ...report, sessions: [report.sessions[0], other] });
    const cell = text.split("\n")[1].split("\t")[0];
    expect(cell).toBe("012345678");
    expect(text).toContain(`dure attach ${cell} --workspace `);
  });

  it("names it on one shown Session, and among several backends' rows", async () => {
    const fixture = backend();
    const shown = await withFolderQuestions(async () => ({ ...listing([]), kind: "dure.sessions.show", session: waitingRow() }))(fixture);
    expect(shown.session.folderQuestion).toMatchObject({ agentId: "agent-1" });

    const merged = formatAllBackendsSessionQuery({ backends: [], sessions: [{ ...shown.session, backendProfileId: "local" }] });
    expect(merged).toContain("folder_question");
    expect(merged).toContain("--backend local");
  });

  it("takes no question from a record of another Session of the same Agent", async () => {
    // After an account switch or a restart, the Run's record still has the gate
    // of the Session it launched.
    for (const row of [{ sessionId: "session-after-switch" }, { generation: { terminalEpoch: "terminal-later" } }]) {
      const fixture = backend();
      const report = await list([waitingRow(row)], fixture);
      expect(fixture.operations).toEqual(["agent_spawn.list", "agent_spawn.status"]);
      expect(report.sessions[0].folderQuestion).toBeNull();
      expect(activities(report)).toEqual(["input_required"]);
    }
  });

  it("asks at most 16 rows, and no backend over SSH", async () => {
    const fixture = backend();
    const report = await list(Array.from({ length: 20 }, () => waitingRow()), fixture);
    expect(fixture.operations).toHaveLength(32);
    expect(report.sessions.filter((session) => session.folderQuestion)).toHaveLength(16);

    const remote = { ...backend(), backend: { profile: { id: "devbox", transport: { kind: "ssh" } } } };
    expect(activities(await list([waitingRow()], remote))).toEqual(["input_required"]);
    expect(remote.operations).toEqual([]);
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
      waitingRow({ state: { startupGate: "login", source: "provider_event" } }),
      // It asks a person something in its first turn, after the folder question.
      waitingRow({ state: { source: "provider_event" } }),
      // The Host waits for a person itself, for another reason.
      waitingRow({ state: { inputReason: "first_run_prompt" } }),
      waitingRow({ state: { inputReason: "held_prompts" } }),
      waitingRow({ liveness: { state: "exited", observedAtMs: 1 } }),
      waitingRow({ clientProjection: { state: "absent", agents: [] } }),
    ];
    const report = await list(rows, fixture);
    expect(fixture.operations).toEqual([]);
    expect(report.sessions.map((session) => session.folderQuestion)).toEqual(rows.map(() => null));
  });

  it("stays input_required at another first-run question and when the backend cannot say", async () => {
    const codeMode = gatedReceipt();
    codeMode.completed[1].evidence.startup_gate.kind = "code_mode";
    codeMode.recovery.error_code = "agent_spawn_prompt_behind_code_mode";
    const plain = gatedReceipt();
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
