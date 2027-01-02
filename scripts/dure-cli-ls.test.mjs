import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  hmuxSession,
  hostGeneration,
  installHmuxStub,
  installRemoteBackendFixture,
  runSessionCli,
  runSessionCliAsync,
  writeRegistry,
} from "./lib/dure-session-test-fixture.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";
import { trustGatedNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import { RECOVERY_WAITS_CAPABILITY } from "../cli/lib/recovery-waits.mjs";
import { collectLiveFirstSessionQuery } from "../cli/lib/session-census.mjs";
import {
  collectSessionQuery,
  sessionPageNotice,
  sessionQueryExitCode,
} from "../cli/lib/session-query.mjs";
import { collectAllBackendsSessionQuery } from "../cli/lib/session-query-all-backends.mjs";
import { heldColumn } from "../cli/lib/session-activity.mjs";
import { attachChatRuntimes } from "../cli/lib/session-chat-runtime.mjs";
import {
  withBackendProjections,
  withChatRuntimes,
  withInstalledHostBuild,
  withRecoveryWaits,
  withRestingAgents,
  withTurnModels,
} from "../cli/lib/session-query-collector.mjs";
import { NATIVE_SESSION_RESOLVE_CAPABILITY } from "../cli/lib/run-agent-selection.mjs";
import { NATIVE_SESSION_LIST_CAPABILITY } from "../cli/lib/session-backend-projection.mjs";
import { sessionTableRow } from "../cli/lib/session-table.mjs";
import { shortId } from "../cli/lib/short-id.mjs";

const temporaryRoots = [];

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-ls-"));
  temporaryRoots.push(root);
  return root;
}

describe("dure ls canonical session projection", () => {
  it("lists exact local Sessions without app state", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession()]);

    const result = runSessionCli(root, hmux, ["ls", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(existsSync(join(root, "agents.json"))).toBe(false);
    expect(existsSync(join(root, "server.json"))).toBe(false);
    expect(JSON.parse(result.stdout)).toMatchObject({
      schemaVersion: 1,
      apiVersion: "dure.sessions/v1",
      kind: "dure.sessions.list",
      complete: true,
      source: { kind: "local_hmux", appDaemonRequired: false },
      sessions: [
        {
          sessionId: "session-1",
          workspaceId: "workspace-1",
          liveness: { state: "alive", exactGeneration: true },
        },
      ],
    });
  });

  it("shows each Session and workspace by its short ID, longer only where 8 characters fit two (#2924)", () => {
    const root = temporaryRoot();
    const part = (tail) => `970661a0${tail.repeat(24)}`;
    const own = { sessionId: `session-${part("b")}`, workspaceId: `workspace-${part("b")}` };
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { session_id: own.sessionId, workspace_id: own.workspaceId }),
      hmuxSession(2, { session_id: `runtime-native-${part("f")}`, workspace_id: "proj-AQQ6h5bq" }),
      hmuxSession(3, { session_id: `managed_shell_12345678${"c".repeat(24)}`, workspace_id: "dure-local-shells-v1" }),
    ]);
    // An Agent the app knows only by its ID, as one started without a name.
    const agentId = `agent-${part("b")}`;
    writeRegistry(root, [{ ...localAgent(agentId), sessionId: own.sessionId,
      runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration(own) } }]);

    const [header, ...rows] = runSessionCli(root, hmux, ["ls"]).stdout.trim().split("\n");
    const columns = header.split("\t");
    // Scripts read the columns by position, so none moves.
    expect(columns.slice(0, 3)).toEqual(["SESSION", "WORKSPACE", "PROVIDER"]);
    const cells = rows.map((row) => row.split("\t")).map((cell) => [cell[0], cell[1], cell[columns.indexOf("AGENTS")]]);
    // A workspace that is not generated, such as a project's, stays whole.
    expect(cells).toEqual(expect.arrayContaining([["970661a0b", "970661a0b", "970661a0b"],
      ["970661a0f", "proj-AQQ6h5bq", "-"], ["12345678", "dure-local-shells-v1", "-"]]));
    expect(cells).toHaveLength(3);

    const json = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout);
    expect(json.sessions.map(({ sessionId, workspaceId }) => [sessionId, workspaceId])).toEqual(expect.arrayContaining([
      [own.sessionId, own.workspaceId], [`runtime-native-${part("f")}`, "proj-AQQ6h5bq"]]));
    expect(json.sessions.find((session) => session.sessionId === own.sessionId).clientProjection.agents[0].id)
      .toBe(agentId);
  });

  it("shows CWD in table output when working directory is available", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        workingDirectory: {
          terminal_epoch: "terminal-1",
          observed_through_output_seq: "11",
          path: "/home/user/project",
          source: "process_inspection",
        },
      }),
    ], {
      capabilities: [
        "bounded_session_catalog_query_v1",
        "exact_session_probe_runtime_state_v1",
        "exact_session_probe_working_directory_v1",
      ],
    });

    const result = runSessionCli(root, hmux, ["ls"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("/home/user/project");
  });

  it("leaves CWD empty when Hmux predates the working directory probe", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1)], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const result = runSessionCli(root, hmux, ["ls", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const [session] = JSON.parse(result.stdout).sessions;
    expect(session.liveness.state).toBe("alive");
    expect(session.cwd).toBeNull();
  });

  it("shows CWD in JSON output when working directory is available", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        workingDirectory: {
          terminal_epoch: "terminal-1",
          observed_through_output_seq: "11",
          path: "/home/user/project",
          source: "process_inspection",
        },
      }),
    ], {
      capabilities: [
        "bounded_session_catalog_query_v1",
        "exact_session_probe_working_directory_v1",
      ],
    });

    const result = runSessionCli(root, hmux, ["ls", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions[0].cwd).toBe("/home/user/project");
  });

  it("shows dash for CWD in table output when working directory is unavailable", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { workingDirectory: undefined }),
    ]);

    const result = runSessionCli(root, hmux, ["ls"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const lines = result.stdout.trim().split("\n");
    expect(lines.length).toBeGreaterThanOrEqual(2);
    const dataLine = lines[1];
    const columns = dataLine.split("\t");
    const cwdIndex = lines[0].split("\t").indexOf("CWD");
    expect(cwdIndex).toBeGreaterThan(-1);
    expect(columns[cwdIndex]).toBe("-");
  });

  it("shows activity state in table output when agent runtime state is available", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "3",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "working",
          attention: "none",
          attention_id: null,
          source: "provider_event",
          turn_completed_count: "0",
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const result = runSessionCli(root, hmux, ["ls"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("working");
  });

  it.each(["working", "waiting"])("shows compacting but keeps %s in the JSON activity", (activity) => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1, {
      agentRuntimeState: {
        terminal_epoch: "terminal-1", revision: "3", observed_through_output_seq: "11",
        lifecycle: "running", activity, attention: "none", source: "provider_event",
        compacting_since_unix_ms: 1700000000000, turn_completed_count: "0", attention_id: null,
      },
    })], { capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"] });
    expect(runSessionCli(root, hmux, ["ls"]).stdout).toMatch(/compacting for \d+[dhms]/u);
    const row = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout).sessions[0];
    expect(row.runtime.agentRuntimeState).toMatchObject({ activity, compactingSinceMs: 1700000000000 });
  });

  it("shows a quiet hour without changing the activity of a running turn", () => {
    const root = temporaryRoot();
    const since = Date.now() - 83 * 60_000;
    const hmux = installHmuxStub(root, [hmuxSession(1, {
      agentRuntimeState: {
        terminal_epoch: "terminal-1", revision: "3", observed_through_output_seq: "11",
        lifecycle: "running", activity: "working", attention: "none", source: "provider_event",
        quiet_since_unix_ms: since, turn_completed_count: "0", attention_id: null,
      },
    })], { capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"] });
    expect(runSessionCli(root, hmux, ["ls"]).stdout).toContain("no output for 1h 23m");
    const [row] = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout).sessions;
    expect(row.runtime.agentRuntimeState).toMatchObject({ activity: "working", quietSinceMs: since });
  });

  it("shows a ready prompt with background work in flight", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "4",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "working",
          attention: "none",
          attention_id: null,
          source: "provider_event",
          turn_completed_count: "0",
          background_work: true, quiet_since_unix_ms: 1700000000000,
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("ACTIVITY")]).toBe("waiting+background");
    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const state = JSON.parse(json.stdout).sessions[0].runtime.agentRuntimeState;
    expect(state.activity).toBe("working");
    expect(state.backgroundWork).toBe(true);
    expect(state.quietSinceMs).toBeUndefined();
  });

  it("shows how many messages unsent input holds and for how long", () => {
    const root = temporaryRoot();
    const sinceMs = Date.now() - 12 * 60_000;
    const held = (lifecycle) => ({
      terminal_epoch: "terminal-1",
      revision: "5",
      observed_through_output_seq: "11",
      lifecycle,
      activity: "waiting",
      attention: "none",
      attention_id: null,
      source: "provider_event",
      turn_completed_count: "0",
      held_prompts: { count: "3", since_unix_ms: String(sinceMs) },
    });
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { agentRuntimeState: held("running") }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    const columns = header.split("\t");
    expect(columns.indexOf("HELD")).toBe(columns.indexOf("IDLE") + 1);
    expect(row.split("\t")[columns.indexOf("HELD")]).toMatch(/^3 for 1[23]m \d+s$/);
    expect(row.split("\t")[columns.indexOf("IDLE")]).toBe("-");
    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const [session] = JSON.parse(json.stdout).sessions;
    expect(session.heldPrompts).toEqual({ count: 3, sinceMs });
    expect(session.fieldSources.heldPrompts).toBe("hmux_host");
    expect(session.runtime.agentRuntimeState.heldPrompts).toEqual({ count: 3, sinceMs });

    const openedRoot = temporaryRoot();
    const opened = installHmuxStub(openedRoot, [
      hmuxSession(1, {
        agentRuntimeState: {
          ...held("running"),
          held_prompts: { count: "3", since_unix_ms: String(sinceMs), opened_by_enter: true },
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });
    expect(JSON.parse(runSessionCli(openedRoot, opened, ["ls", "--json"]).stdout).sessions[0].heldPrompts)
      .toEqual({ count: 3, sinceMs, openedByEnter: true });

    const malformedRoot = temporaryRoot();
    const malformed = installHmuxStub(malformedRoot, [
      hmuxSession(1, {
        agentRuntimeState: { ...held("running"), held_prompts: { count: "0", since_unix_ms: "1" } },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });
    const none = JSON.parse(runSessionCli(malformedRoot, malformed, ["ls", "--json"]).stdout).sessions[0];
    expect(none.runtime.agentRuntimeState.activity).toBe("waiting");
    expect(none.heldPrompts).toBeNull();
    expect(none.fieldSources.heldPrompts).toBe("unavailable");
  });

  it("shows the attention the provider asked for instead of a waiting activity", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "2",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attention_id: "attention-2",
          source: "provider_event",
          turn_completed_count: "0",
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("ACTIVITY")]).toBe("input_required");
    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const state = JSON.parse(json.stdout).sessions[0].runtime.agentRuntimeState;
    expect(state.activity).toBe("waiting");
    expect(state.attention).toBe("input_required");
  });

  it("names the limit a failed turn stopped at, so a sender sees it before writing", () => {
    const root = temporaryRoot();
    const failed = (turnFailure) => hmuxSession(1, {
      agentRuntimeState: {
        terminal_epoch: "terminal-1",
        revision: "6",
        observed_through_output_seq: "11",
        lifecycle: "running",
        activity: "waiting",
        attention: "error",
        attention_id: "attention-6",
        source: "provider_event",
        turn_completed_count: "1",
        ...(turnFailure ? { turn_failure: turnFailure } : {}),
      },
    });
    const capabilities = ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"];
    const hmux = installHmuxStub(root, [failed("rate_limit")], { capabilities });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("ACTIVITY")]).toBe("error:rate_limit");
    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const state = JSON.parse(json.stdout).sessions[0].runtime.agentRuntimeState;
    expect(state).toMatchObject({ attention: "error", attentionId: "attention-6", turnFailure: "rate_limit" });

    // A Host that predates the reason still shows the plain error.
    const olderRoot = temporaryRoot();
    const older = installHmuxStub(olderRoot, [failed(undefined)], { capabilities });
    const [olderHeader, olderRow] = runSessionCli(olderRoot, older, ["ls"]).stdout.trim().split("\n");
    expect(olderRow.split("\t")[olderHeader.split("\t").indexOf("ACTIVITY")]).toBe("error");
  });

  it("shows a provider stopped at its sign-in as signed out", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "2",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attention_id: "attention-2",
          source: "provider_event",
          turn_completed_count: "3",
          startup_gate: "login",
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("ACTIVITY")]).toBe("signed_out");
    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const state = JSON.parse(json.stdout).sessions[0].runtime.agentRuntimeState;
    expect(state.attention).toBe("input_required");
    expect(state.startupGate).toBe("login");
  });

  it("names Claude's one-time Code Mode question, and a plain wait where the Host does not say it", () => {
    const state = {
      terminal_epoch: "terminal-1",
      revision: "2",
      observed_through_output_seq: "11",
      lifecycle: "running",
      activity: "waiting",
      attention: "input_required",
      attention_id: "attention-2",
      source: "process_lifecycle",
      turn_completed_count: "0",
    };
    const read = (agentRuntimeState) => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(root, [hmuxSession(1, { agentRuntimeState })], {
        capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
      });
      const table = runSessionCli(root, hmux, ["ls"]);
      expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
      const [header, row] = table.stdout.trim().split("\n");
      return {
        activity: row.split("\t")[header.split("\t").indexOf("ACTIVITY")],
        gate: JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout).sessions[0].runtime.agentRuntimeState.startupGate,
      };
    };
    expect(read({ ...state, input_reason: "first_run_prompt" })).toEqual({ activity: "code_mode_question", gate: "code_mode" });
    // An older Host raises the wait without a reason, or none at all.
    expect(read(state)).toEqual({ activity: "input_required", gate: undefined });
    expect(read({ ...state, attention: "none", attention_id: null, input_reason: "first_run_prompt" }))
      .toEqual({ activity: "waiting", gate: undefined });
  });

  it("says what became of the prompt a Host held, and nothing for what it doesn't know (#4363)", () => {
    const state = { terminal_epoch: "terminal-1", revision: "2", observed_through_output_seq: "11", lifecycle: "running",
      activity: "waiting", attention: "none", attention_id: null, source: "process_lifecycle", turn_completed_count: "0" };
    const read = (fresh_prompt) => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(root, [hmuxSession(1, { agentRuntimeState: { ...state, fresh_prompt } })], {
        capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
      });
      const { agentRuntimeState } = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout).sessions[0].runtime;
      expect(agentRuntimeState).toMatchObject({ activity: "waiting" });
      return agentRuntimeState.freshPrompt;
    };
    expect(read({ state: "held" })).toEqual({ state: "held" });
    expect(read({ state: "let_go", reason: "agent_exited" })).toEqual({ state: "let_go", reason: "agent_exited" });
    // An older Host, then a newer one.
    for (const unknown of [undefined, { state: "handed_over" }, { state: "let_go", reason: "moon_phase" }, "held"]) {
      expect(read(unknown)).toBeUndefined();
    }
  });

  it("drops a startup gate that does not ride a running input request", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "2",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          attention_id: "attention-2",
          source: "provider_event",
          turn_completed_count: "3",
          startup_gate: "login",
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const state = JSON.parse(json.stdout).sessions[0].runtime.agentRuntimeState;
    expect(state.attention).toBe("error");
    expect(state.startupGate).toBeUndefined();
  });

  it("shows activity state in JSON output when agent runtime state is available", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "3",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "waiting",
          attention: "none",
          attention_id: null,
          source: "provider_event",
          turn_completed_count: "1",
        },
      }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const result = runSessionCli(root, hmux, ["ls", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions[0].runtime.agentRuntimeState.activity).toBe("waiting");
  });

  const IDLE_CAPABILITIES = [
    "bounded_session_catalog_query_v1",
    "exact_session_probe_runtime_state_v1",
    "exact_session_probe_semantic_idle_v1",
  ];
  const waitingState = {
    terminal_epoch: "terminal-1",
    revision: "3",
    observed_through_output_seq: "11",
    lifecycle: "running",
    activity: "waiting",
    attention: "none",
    attention_id: null,
    source: "provider_event",
    turn_completed_count: "1",
  };

  it("says since when a waiting agent has been idle", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { agentRuntimeState: waitingState, semanticIdleMs: "125000" }),
    ], { capabilities: IDLE_CAPABILITIES });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [session] = JSON.parse(json.stdout).sessions;
    expect(session.runtime.semanticIdleMs).toBe("125000");
    expect(session.idleSinceMs).toBe(session.liveness.observedAtMs - 125_000);
    expect(session.fieldSources.idleSinceMs).toBe("hmux_host");

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row] = table.stdout.trim().split("\n");
    const columns = header.split("\t");
    expect(columns.indexOf("IDLE")).toBe(columns.indexOf("ACTIVITY") + 1);
    expect(row.split("\t")[columns.indexOf("IDLE")]).toBe("2m 5s");
  });

  it("leaves the idle time unknown when Hmux predates the semantic idle probe", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { agentRuntimeState: waitingState, semanticIdleMs: "125000" }),
    ], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [session] = JSON.parse(json.stdout).sessions;
    // The older binary refuses the flag it does not know, so the probe still
    // has to report the activity without it.
    expect(session.runtime.agentRuntimeState.activity).toBe("waiting");
    expect(session.runtime.semanticIdleMs).toBeNull();
    expect(session.idleSinceMs).toBeNull();
    expect(session.fieldSources.idleSinceMs).toBe("unavailable");

    const table = runSessionCli(root, hmux, ["ls"]);
    const [header, row] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("IDLE")]).toBe("-");
  });

  it("never reports an idle time for an agent that is working or needs attention", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, {
        agentRuntimeState: { ...waitingState, activity: "working" },
        semanticIdleMs: "5000",
      }),
      hmuxSession(2, {
        agentRuntimeState: {
          ...waitingState,
          attention: "input_required",
          attention_id: "attention-2",
        },
        semanticIdleMs: "5000",
      }),
    ], { capabilities: IDLE_CAPABILITIES });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    for (const session of JSON.parse(json.stdout).sessions) {
      expect(session.runtime.semanticIdleMs).toBeNull();
      expect(session.idleSinceMs).toBeNull();
    }
  });

  const LOAD_CAPABILITIES = [
    "bounded_session_catalog_query_v1",
    "exact_session_probe_process_load_v1",
  ];
  const processLoad = { cpu_percent: 230, process_count: 12, window_ms: 3250 };

  it("shows how much each Session's process tree is using", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { processLoad }),
      hmuxSession(2, { processLoad: { ...processLoad, cpu_percent: 0, process_count: 1 } }),
    ], { capabilities: LOAD_CAPABILITIES });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [busy, quiet] = JSON.parse(json.stdout).sessions;
    expect(busy.processLoad).toEqual({ cpuPercent: 230, processCount: 12, windowMs: 3250 });
    expect(busy.fieldSources.processLoad).toBe("hmux_host");
    expect(quiet.processLoad).toMatchObject({ cpuPercent: 0, processCount: 1 });

    const table = runSessionCli(root, hmux, ["ls"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, ...rows] = table.stdout.trim().split("\n");
    const columns = header.split("\t");
    expect(columns.slice(columns.indexOf("LIVE"), columns.indexOf("LIVE") + 3))
      .toEqual(["LIVE", "CPU", "PROCS"]);
    const cells = (row, name) => row.split("\t")[columns.indexOf(name)];
    expect(rows.map((row) => [cells(row, "CPU"), cells(row, "PROCS")]))
      .toEqual([["230%", "12"], ["0%", "1"]]);
  });

  it("leaves the load unknown when Hmux predates the process load probe", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1, { processLoad })]);

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    // The older binary refuses a flag it does not know; the probe must still
    // establish liveness without it.
    const [session] = JSON.parse(json.stdout).sessions;
    expect(session.liveness.state).toBe("alive");
    expect(session.processLoad).toBeNull();
    expect(session.fieldSources.processLoad).toBe("unavailable");

    const table = runSessionCli(root, hmux, ["ls"]);
    const [header, row] = table.stdout.trim().split("\n");
    const columns = header.split("\t");
    expect(row.split("\t")[columns.indexOf("CPU")]).toBe("-");
    expect(row.split("\t")[columns.indexOf("PROCS")]).toBe("-");
  });

  const CONVERSATION_CAPABILITIES = [
    "bounded_session_catalog_query_v1",
    "exact_session_probe_runtime_state_v1",
    "exact_session_probe_provider_conversation_identity_v1",
  ];

  it("shows a local session's conversation when Hmux supports the conversation identity probe", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1)], {
      capabilities: CONVERSATION_CAPABILITIES,
    });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [session] = JSON.parse(json.stdout).sessions;
    expect(session.conversationId).toBe("conversation-1");
    expect(session.fieldSources.conversationId).toBe("hmux_host");
    expect(session.runtime.conversationIdentity).toMatchObject({
      sessionId: "session-1",
      workspaceId: "workspace-1",
      providerId: "codex",
      conversationId: "conversation-1",
      source: "provider_event",
    });
  });

  it("leaves the conversation unavailable when Hmux predates the conversation identity probe", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1)], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"],
    });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [session] = JSON.parse(json.stdout).sessions;
    expect(session.liveness.state).toBe("alive");
    expect(session.conversationId).toBeNull();
    expect(session.runtime.conversationIdentity).toBeNull();
    expect(session.fieldSources.conversationId).toBe("unavailable");
  });

  it("filters sessions with --alive to show only live sessions", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { lifecycle: "ready", health: "healthy" }),
      hmuxSession(2, { lifecycle: "exited", health: "exited", exit: { kind: "normal", exit_code: 0 } }),
    ]);

    const result = runSessionCli(root, hmux, ["ls", "--alive", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions).toHaveLength(1);
    expect(parsed.sessions[0].sessionId).toBe("session-1");
  });

  it("finds a live successor that sorts past the first page while its exited predecessor keeps priority", () => {
    const root = temporaryRoot();
    const exited = { lifecycle: "exited", health: "exited", manifestLifecycle: "exited",
      effectiveLifecycle: "exited", exit: { kind: "normal", exit_code: 0 } };
    // An account switch leaves the predecessor as an exited tombstone and starts
    // an unnamed successor in the same workspace; the app registry still names
    // the predecessor until it re-projects the transition.
    const sessions = [
      ...Array.from({ length: 140 }, (_, index) => hmuxSession(index + 1, exited)),
      hmuxSession(141, { session_id: "runtime-native-successor", workspace_id: "workspace-zz-lead" }),
    ];
    const hmux = installHmuxStub(root, sessions, {
      capabilities: ["bounded_session_catalog_query_v1", "bounded_session_catalog_pagination_v1"],
    });
    writeRegistry(root, [{
      id: "agent-lead", name: "lead", displayName: "lead", sessionId: "session-1",
      provider: "codex", worktree: "/repo",
      runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration() },
    }]);

    const result = runSessionCli(root, hmux, ["ls", "--alive", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions.map((session) => session.sessionId)).toEqual(["runtime-native-successor"]);
    expect(parsed).toMatchObject({
      inventoryComplete: true, aliveComplete: true, truncation: { items: false, omittedCount: 0 },
    });
  });

  it("keeps --alive to the first page with its truncation when Hmux cannot paginate", () => {
    const root = temporaryRoot();
    const exited = { lifecycle: "exited", health: "exited", exit: { kind: "normal", exit_code: 0 } };
    const sessions = [
      ...Array.from({ length: 129 }, (_, index) => hmuxSession(index + 1, exited)),
      hmuxSession(130, { session_id: "runtime-native-successor", workspace_id: "workspace-zz-lead" }),
    ];
    const hmux = installHmuxStub(root, sessions);

    const result = runSessionCli(root, hmux, ["ls", "--alive"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("Inventory truncated; live sessions may be missing.");
  });

  describe("plain dure ls lists live Sessions first", () => {
    const exited = { lifecycle: "exited", health: "exited", manifestLifecycle: "exited",
      effectiveLifecycle: "exited", exit: { kind: "normal", exit_code: 0 } };
    const paginated = {
      capabilities: ["bounded_session_catalog_query_v1", "bounded_session_catalog_pagination_v1"],
    };
    const ids = (report) => report.sessions.map((session) => session.sessionId);

    it("puts live Sessions before finished ones on a page that holds the whole census", () => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(root, [hmuxSession(1, exited), hmuxSession(2)]);

      const parsed = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout);

      expect(ids(parsed)).toEqual(["session-2", "session-1"]);
      expect(parsed).toMatchObject({ inventoryComplete: true, aliveComplete: true });
    });

    it("lists a live Session that finished Sessions push past the first page (#1255)", () => {
      const root = temporaryRoot();
      // A workspace with a long history of finished runs: the first page fills
      // with them while a teammate that is still running sorts after them.
      const hmux = installHmuxStub(root, [
        ...Array.from({ length: 140 }, (_, index) => hmuxSession(index + 1, exited)),
        hmuxSession(141, { session_id: "teammate", workspace_id: "workspace-zz-team" }),
      ], paginated);

      const result = runSessionCli(root, hmux, ["ls", "--json"]);

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      const parsed = JSON.parse(result.stdout);
      expect(ids(parsed)[0]).toBe("teammate");
      expect(parsed.sessions).toHaveLength(128);
      expect(parsed).toMatchObject({
        inventoryComplete: false,
        aliveComplete: true,
        truncation: { items: true, omittedCount: 13 },
      });
      expect(parsed).not.toHaveProperty("pagination");
      const table = runSessionCli(root, hmux, ["ls"]).stdout.trim().split("\n");
      expect(table[1].split("\t")[0]).toBe("teammate");
      expect(table.at(-1)).toBe(
        "Every live session is listed. Not shown: 13 sessions that are not alive. " +
          "Use dure ls --cursor start to enumerate all pages.",
      );
    });

    it("keeps the first page, live rows first, when Hmux cannot paginate", () => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(root, [
        hmuxSession(1),
        ...Array.from({ length: 128 }, (_, index) => hmuxSession(index + 2, exited)),
        hmuxSession(130, { session_id: "teammate", workspace_id: "workspace-zz-team" }),
      ]);

      const parsed = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout);

      expect(ids(parsed)[0]).toBe("session-1");
      expect(ids(parsed)).not.toContain("teammate");
      expect(parsed).toMatchObject({
        aliveComplete: false, truncation: { items: true, omittedCount: 2 },
      });
      expect(runSessionCli(root, hmux, ["ls"]).stdout.trim().split("\n").at(-1)).toBe(
        "Inventory truncated; live sessions may be missing. " +
          "Use dure ls --cursor start to enumerate all pages.",
      );
    });

    it("says live Sessions may be missing when more are alive than a page holds", () => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(
        root,
        Array.from({ length: 130 }, (_, index) => hmuxSession(index + 1)),
        paginated,
      );

      const parsed = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout);

      expect(parsed.sessions).toHaveLength(128);
      expect(parsed).toMatchObject({
        aliveComplete: false, truncation: { items: true, omittedCount: 2 },
      });
    });

    // Projected rows and pages for collecting without Hmux.
    const row = (id, health) => ({
      sessionId: `session-${id}`, workspaceId: "workspace-1",
      liveness: { state: { healthy: "alive", exited: "exited" }[health] ?? "unknown", health },
    });
    const page = (sessions, { maxItems = 128, nextCursor } = {}) => ({
      kind: "dure.sessions.list", sessions, inventoryComplete: false, observationComplete: true,
      truncation: { items: true, omittedCount: 5000 }, limits: { maxItems },
      durationMs: 1, source: { kind: "local_hmux" },
      ...(nextCursor === undefined ? {} : { pagination: { nextCursor, consistency: "live" } }),
    });

    it("says live Sessions may be missing when the census outlasts the pages it reads", async () => {
      let pages = 0;
      const collect = async ({ cursor }) => {
        if (cursor === undefined) return page([row(0, "exited")]);
        pages += 1;
        return page([row(pages, "healthy")], { nextCursor: `after-${pages}` });
      };

      const listing = await collectLiveFirstSessionQuery({}, collect);

      expect(pages).toBe(16);
      expect(ids(listing)).toEqual([
        ...Array.from({ length: 16 }, (_, index) => `session-${index + 1}`),
        "session-0",
      ]);
      expect(listing).toMatchObject({ aliveComplete: false, truncation: { items: true } });
      expect(sessionPageNotice(listing)).toBe(
        "Inventory truncated; live sessions may be missing. " +
          "Use dure ls --cursor start to enumerate all pages.",
      );
    });

    it("counts a left-out row it could not probe as possibly live", async () => {
      const listing = (left) => collectLiveFirstSessionQuery({}, async ({ cursor }) =>
        cursor === undefined
          ? page([row(1, "exited")], { maxItems: 1 })
          : page([row(1, "exited"), row(2, left)], { maxItems: 1, nextCursor: null }));

      const unprobed = await listing("unprobed");
      const exited = await listing("exited");

      expect(ids(unprobed)).toEqual(["session-1"]);
      expect(unprobed).toMatchObject({ aliveComplete: false, truncation: { omittedCount: 1 } });
      expect(exited).toMatchObject({ aliveComplete: true, truncation: { omittedCount: 1 } });
      expect(sessionPageNotice(exited)).toBe(
        "Every live session is listed. Not shown: 1 session that is not alive. " +
          "Use dure ls --cursor start to enumerate all pages.",
      );
    });

    it("keeps an explicit cursor page in census order", () => {
      const root = temporaryRoot();
      const hmux = installHmuxStub(root, [hmuxSession(1, exited), hmuxSession(2)], paginated);

      const parsed = JSON.parse(runSessionCli(root, hmux, ["ls", "--cursor", "start", "--json"]).stdout);

      expect(ids(parsed)).toEqual(["session-1", "session-2"]);
      expect(parsed).toMatchObject({ aliveComplete: true, pagination: { nextCursor: null } });
    });
  });

  it("filters sessions with --hide-provider to exclude specific providers", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { provider_id: "codex" }),
      hmuxSession(2, { provider_id: "local-shell" }),
      hmuxSession(3, { provider_id: "claude" }),
    ]);

    const result = runSessionCli(root, hmux, ["ls", "--hide-provider", "local-shell", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions).toHaveLength(2);
    expect(parsed.sessions[0].sessionId).toBe("session-1");
    expect(parsed.sessions[1].sessionId).toBe("session-3");
  });

  it("supports multiple --hide-provider flags", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { provider_id: "codex" }),
      hmuxSession(2, { provider_id: "local-shell" }),
      hmuxSession(3, { provider_id: "claude" }),
      hmuxSession(4, { provider_id: "cursor" }),
    ]);

    const result = runSessionCli(
      root,
      hmux,
      ["ls", "--hide-provider", "local-shell", "--hide-provider", "cursor", "--json"]
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions).toHaveLength(2);
    expect(parsed.sessions[0].provider.id).toBe("codex");
    expect(parsed.sessions[1].provider.id).toBe("claude");
  });

  it("combines --alive and --hide-provider filters", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { lifecycle: "ready", health: "healthy", provider_id: "codex" }),
      hmuxSession(2, { lifecycle: "exited", health: "exited", provider_id: "codex", exit: { kind: "normal", exit_code: 0 } }),
      hmuxSession(3, { lifecycle: "ready", health: "healthy", provider_id: "local-shell" }),
    ]);

    const result = runSessionCli(
      root,
      hmux,
      ["ls", "--alive", "--hide-provider", "local-shell", "--json"]
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const parsed = JSON.parse(result.stdout);
    expect(parsed.sessions).toHaveLength(1);
    expect(parsed.sessions[0].sessionId).toBe("session-1");
  });

  it("uses sessions.list through the selected backend profile", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [hmuxSession()]);

    const result = runSessionCli(
      root,
      hmux,
      ["ls", "--backend", "remote-build", "--json"],
      {
        PATH: `${remote.bin}:${process.env.PATH}`,
        DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
        DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
        DURE_SESSION_REQUEST_LOG: remote.requestLog,
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(existsSync(join(root, "agents.json"))).toBe(false);
    expect(existsSync(join(root, "server.json"))).toBe(false);
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.sessions.list",
      source: {
        kind: "backend_profile",
        appDaemonRequired: false,
        profileId: "remote-build",
      },
      sessions: [{ sessionId: "session-1", workspaceId: "workspace-1" }],
    });
    const requests = readFileSync(remote.requestLog, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    // The listing and the backend's release, which requires no capability
    // the profile might not declare.
    expect(requests.map((request) => request.operation).sort()).toEqual([
      "backend.release",
      "sessions.list",
    ]);
    expect(requests.find((request) => request.operation === "sessions.list")).toMatchObject({
      expected: { requiredCapabilities: ["sessions.list"] },
    });
    expect(requests.find((request) => request.operation === "backend.release")).toMatchObject({
      expected: { requiredCapabilities: [] },
      body: { schemaVersion: 1 },
    });
  });
});

describe("dure ls --all-backends", () => {
  const DOWN_HOST = "down.example.test";

  /** Two backends, or with `oneBackend` one that two profiles reach. */
  function installBackends(root, sessions, { unreachableHosts = [], oneBackend = false, options = {} } = {}) {
    const second = oneBackend ? "remote-generation-1" : "remote-generation-2";
    const remote = installRemoteBackendFixture(root, sessions, {
      unreachableHosts,
      generations: { [DOWN_HOST]: second },
      ...options,
    });
    const profiles = [
      sshBackendProfile({ id: "remote-build", defaultProfile: true }),
      sshBackendProfile({ id: "remote-down", host: DOWN_HOST, generation: second }),
    ];
    writeFileSync(
      join(root, "backend-profiles.json"),
      JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles }),
      { mode: 0o600 },
    );
    writeFileSync(
      join(root, "backend-ssh-references.json"),
      JSON.stringify({
        schemaVersion: 1,
        kind: "dure.backend_ssh_references",
        references: profiles.map(({ id }) => ({
          reference: `known-hosts-profile:${id}`,
          kind: "known_hosts_file",
          path: remote.knownHostsFile,
        })),
      }),
      { mode: 0o600 },
    );
    return { PATH: `${remote.bin}:${process.env.PATH}` };
  }

  function unusedHmux(root) {
    return installHmuxStub(root, { error: "must not execute" }, { status: 77 });
  }

  it("prints one table with a backend column and reports an unreachable backend beside it", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()], { unreachableHosts: [DOWN_HOST] });

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const [header, row, ...notices] = result.stdout.trim().split("\n");
    expect(header.split("\t").slice(0, 2)).toEqual(["BACKEND", "SESSION"]);
    expect(row.split("\t").slice(0, 2)).toEqual(["remote-build", "session-1"]);
    expect(notices).toEqual([
      expect.stringMatching(/^Backend remote-down unavailable: backend_transport_ssh_failed/),
    ]);
  });

  it("carries the backend on each JSON row and the failure on the backend entry", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()], { unreachableHosts: [DOWN_HOST] });

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends", "--json"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({
      kind: "dure.sessions.list",
      complete: false,
      partial: true,
      inventoryComplete: false,
      // The unreachable backend may run live Sessions nobody could list.
      aliveComplete: false,
      source: { kind: "all_backends", appDaemonRequired: false },
      sessions: [{ backendProfileId: "remote-build", sessionId: "session-1" }],
    });
    expect(report.backends).toEqual([
      expect.objectContaining({ backendProfileId: "remote-build", status: "ok", aliveComplete: true }),
      expect.objectContaining({
        backendProfileId: "remote-down",
        status: "error",
        error: expect.objectContaining({ code: "backend_transport_ssh_failed" }),
      }),
    ]);
  });

  it("keeps identical Session IDs from different backends as separate rows", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()]);

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends", "--json"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({ complete: true, partial: false, inventoryComplete: true });
    expect(report.sessions.map((session) => [session.backendProfileId, session.sessionId])).toEqual([
      ["remote-build", "session-1"],
      ["remote-down", "session-1"],
    ]);
  });

  it("lists a backend that two profiles reach once, and names the other profile (#2498)", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()], { oneBackend: true });
    const list = (...options) => runSessionCli(root, unusedHmux(root), ["ls", "--all-backends", ...options], environment);

    const result = list("--json");
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({ complete: true, partial: false, inventoryComplete: true });
    expect(report.sessions.map((session) => [session.backendProfileId, session.sessionId])).toEqual([
      ["remote-build", "session-1"],
    ]);
    expect(report.backends.map((backend) => [backend.backendProfileId, backend.status, backend.sameBackendAs])).toEqual([
      ["remote-build", "ok", undefined],
      ["remote-down", "ok", "remote-build"],
    ]);
    expect(list().stdout.trim().split("\n").slice(1)).toEqual([
      expect.stringMatching(/^remote-build\tsession-1\t/),
      "Backend remote-down is the same backend as remote-build: its agents are listed once.",
    ]);
  });

  it("says nothing of a backend's other profile when no backend has an agent (#2498)", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [], { oneBackend: true });
    expect(runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment).stdout.trim())
      .toBe("No Dure sessions.");
  });

  /** The listing over profiles that all expect one generation, each with the
   * rows its backend answers and the host keys it pins. `agentOn` is the profile
   * this computer knows `session-1`'s Agent by. */
  async function listing(backends, { agentOn } = {}) {
    const by = (id) => backends.find((backend) => backend.id === id);
    return collectAllBackendsSessionQuery({
      query: {
        action: "list",
        registry: agentOn === undefined ? undefined : {
          state: "available", clientId: "client", updatedAtMs: Date.now(),
          agents: [{ id: "agent-1", name: "Reviewer", runtimeBinding: { runtime: "hmux_managed_v1", source: "ssh",
            hostId: agentOn, sessionId: "session-1", workspaceId: "workspace-1" } }],
        },
        requestBackend: async ({ id }) => ({
          backend: { id: "remote-backend", generation: "one" },
          result: { schemaVersion: 1, complete: true, sessions: by(id).sessions,
            ...(by(id).omitted ? { truncation: { items: true, omittedCount: by(id).omitted } } : {}) },
        }),
      },
      collect: collectSessionQuery,
      loadCatalog: () => ({ profiles: backends.map(({ id }) => sshBackendProfile({ id })) }),
      resolveBackend: async (id) => ({ profile: sshBackendProfile({ id }), transportOptions: {} }),
      hostKeysOf: ({ id }) => by(id).keys,
    });
  }
  const rowsOf = (report) => report.sessions.map((session) => [session.backendProfileId, session.sessionId]);
  const ONE = ["ssh-ed25519 one"];

  it("folds no rows of a server that only claims to be the backend, or whose keys can't be named (#2498)", async () => {
    for (const keys of [["ssh-ed25519 its-own"], [...ONE, "ssh-ed25519 its-own"], [], null]) {
      const report = await listing([
        { id: "remote-claims", keys, sessions: [hmuxSession(1, { lifecycle: "exited", health: "exited" })] },
        { id: "remote-build", keys: ONE, sessions: [hmuxSession()] },
      ]);
      expect(rowsOf(report), String(keys)).toEqual([["remote-claims", "session-1"], ["remote-build", "session-1"]]);
      expect(report.backends.some((backend) => backend.sameBackendAs)).toBe(false);
    }
  });

  it("lists every Session one of three profiles answered with, once (#2498)", async () => {
    const report = await listing([
      { id: "a", keys: ONE, sessions: [hmuxSession()] },
      { id: "b", keys: ONE, sessions: [hmuxSession(), hmuxSession(2)] },
      { id: "c", keys: ONE, sessions: [hmuxSession(2), hmuxSession(3)] },
    ]);
    expect(rowsOf(report)).toEqual([["a", "session-1"], ["b", "session-2"], ["c", "session-3"]]);
    expect(report.backends.map((backend) => backend.sameBackendAs)).toEqual([undefined, "a", "a"]);
  });

  it("keeps the row that names the Agent, whichever profile this computer knows it by (#2498)", async () => {
    const sessions = [hmuxSession(), hmuxSession(2)];
    const both = [{ id: "a", keys: ONE, sessions }, { id: "b", keys: ONE, sessions }];
    expect(rowsOf(await listing(both, { agentOn: "b" }))).toEqual([["a", "session-2"], ["b", "session-1"]]);
    expect(rowsOf(await listing(both, { agentOn: "a" }))).toEqual([["a", "session-1"], ["a", "session-2"]]);
  });

  it("goes by the answer that left nothing out (#2498)", async () => {
    const report = await listing([
      { id: "a", keys: ONE, sessions: [hmuxSession()], omitted: 1 },
      { id: "b", keys: ONE, sessions: [hmuxSession(), hmuxSession(2)] },
    ]);
    expect(report.backends.map((backend) => backend.sameBackendAs)).toEqual(["b", undefined]);
    expect(report).toMatchObject({ truncation: { items: false, omittedCount: 0 }, inventoryComplete: true });
    expect(rowsOf(report)).toEqual([["b", "session-1"], ["b", "session-2"]]);
  });

  it("fails without claiming there are no sessions when every backend is unreachable", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()], {
      unreachableHosts: ["remote.example.test", DOWN_HOST],
    });

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment);

    expect(result.status).toBe(2);
    expect(result.stdout).not.toContain("No Dure sessions.");
    expect(result.stdout).toContain("Backend remote-build unavailable:");
    expect(result.stdout).toContain("Backend remote-down unavailable:");
  });

  it("does not report no sessions while a backend is unreachable", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [], { unreachableHosts: [DOWN_HOST] });

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).not.toContain("No Dure sessions.");
    expect(result.stdout).toContain("Backend remote-down unavailable:");
  });

  it("says no sessions when every backend answered with none", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, []);

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout.trim()).toBe("No Dure sessions.");
  });

  it("names the backend whose inventory was truncated", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()], {
      unreachableHosts: [DOWN_HOST],
      options: {
        results: {
          "sessions.list": {
            schemaVersion: 1,
            complete: true,
            sessions: [hmuxSession()],
            truncation: { items: true, omittedCount: 1 },
          },
        },
      },
    });

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends"], environment);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain(
      "remote-build: Inventory truncated; live sessions may be missing. " +
        "Use dure ls --cursor start --backend remote-build to enumerate all pages.",
    );
    const json = JSON.parse(
      runSessionCli(root, unusedHmux(root), ["ls", "--all-backends", "--json"], environment).stdout,
    );
    expect(json.truncation).toEqual({ items: true, omittedCount: 1 });
    expect(json.aliveComplete).toBe(false);
    expect(json.backends[0]).toMatchObject({
      backendProfileId: "remote-build",
      aliveComplete: false,
      truncation: { items: true, omittedCount: 1 },
    });
  });

  it("applies --alive and --hide-provider to every backend's rows", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [
      hmuxSession(1, { provider_id: "codex" }),
      hmuxSession(2, { provider_id: "local-shell" }),
      hmuxSession(3, { lifecycle: "exited", health: "exited", provider_id: "codex", exit: { kind: "normal", exit_code: 0 } }),
    ]);

    const result = runSessionCli(
      root,
      unusedHmux(root),
      ["ls", "--all-backends", "--alive", "--hide-provider", "local-shell", "--json"],
      environment,
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout).sessions.map((session) => [session.backendProfileId, session.sessionId])).toEqual([
      ["remote-build", "session-1"],
      ["remote-down", "session-1"],
    ]);
  });

  it("lists this machine under local without creating a catalog when none is configured", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession()]);

    const result = runSessionCli(root, hmux, ["ls", "--all-backends", "--json"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(existsSync(join(root, "backend-profiles.json"))).toBe(false);
    expect(JSON.parse(result.stdout)).toMatchObject({
      complete: true,
      backends: [{ backendProfileId: "local", status: "ok", source: { kind: "local_hmux" } }],
      sessions: [{ backendProfileId: "local", sessionId: "session-1" }],
    });
  });

  it("reports a broken catalog instead of pretending only this machine exists", () => {
    const root = temporaryRoot();
    const hmux = unusedHmux(root);
    writeFileSync(join(root, "backend-profiles.json"), "{ not json", { mode: 0o600 });

    const result = runSessionCli(root, hmux, ["ls", "--all-backends", "--json"]);

    expect(result.status).toBe(2);
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.sessions.error",
      error: { code: "backend_profiles_json_invalid" },
    });
  });

  it("wins over DURE_BACKEND_PROFILE", () => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()]);

    const result = runSessionCli(root, unusedHmux(root), ["ls", "--all-backends", "--json"], {
      ...environment,
      DURE_BACKEND_PROFILE: "remote-down",
    });

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout).backends).toHaveLength(2);
  });

  it.each([
    [["ls", "--all-backends", "--backend", "remote-build"]],
    [["ls", "--all-backends", "--cursor", "start"]],
    [["sessions", "list", "--all-backends"]],
    [["inspect", "session-1", "--all-backends"]],
  ])("refuses %j before contacting a backend", (args) => {
    const root = temporaryRoot();
    const environment = installBackends(root, [hmuxSession()]);

    const result = runSessionCli(root, unusedHmux(root), args, {
      ...environment,
      DURE_SESSION_REQUEST_LOG: join(root, "requests.jsonl"),
    });

    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("--all-backends");
    expect(existsSync(join(root, "requests.jsonl"))).toBe(false);
  });

  it("keeps remote backends when the local backend service cannot start", async () => {
    const report = await collectAllBackendsSessionQuery({
      query: {
        action: "list",
        requestBackend: async () => ({
          backend: { id: "remote-backend" },
          result: { schemaVersion: 1, complete: true, sessions: [hmuxSession()] },
        }),
      },
      collect: collectSessionQuery,
      loadCatalog: () => ({ profiles: [{ id: "local" }, { id: "remote-build" }] }),
      resolveBackend: async (id) =>
        id === "local"
          ? { error: new LocalBackendError("local_backend_unavailable") }
          : { profile: sshBackendProfile({ id }), transportOptions: {} },
    });

    expect(report.backends[0]).toMatchObject({
      backendProfileId: "local",
      status: "error",
      error: { code: "local_backend_unavailable" },
    });
    expect(report.sessions.map((session) => session.backendProfileId)).toEqual(["remote-build"]);
    expect(sessionQueryExitCode(report)).toBe(0);
  });

  it("keeps the other backends when one backend's response cannot be processed", async () => {
    const requestBackend = async () => ({
      backend: { id: "remote-backend" },
      result: { schemaVersion: 1, complete: true, sessions: [hmuxSession()] },
    });

    const report = await collectAllBackendsSessionQuery({
      query: { action: "list", requestBackend },
      collect: async (query) => {
        if (query.backend.profile?.id === "remote-bad") throw new TypeError("unexpected shape");
        return collectSessionQuery(query);
      },
      loadCatalog: () => ({ profiles: [{ id: "remote-bad" }, { id: "remote-build" }] }),
      resolveBackend: async (id) => ({ profile: sshBackendProfile({ id }), transportOptions: {} }),
    });

    expect(report.backends[0]).toMatchObject({
      backendProfileId: "remote-bad",
      status: "error",
      error: { code: "backend_transport_unavailable" },
    });
    expect(report.sessions.map((session) => session.backendProfileId)).toEqual(["remote-build"]);
  });

  it("leaves plain dure ls without backend fields or a backend column", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession()]);

    const table = runSessionCli(root, hmux, ["ls"]);
    const report = JSON.parse(runSessionCli(root, hmux, ["ls", "--json"]).stdout);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect(table.stdout.split("\t")[0]).toBe("SESSION");
    expect(report.source.kind).toBe("local_hmux");
    expect(report.backends).toBeUndefined();
    expect(report.sessions[0].backendProfileId).toBeUndefined();
  });
});

const SESSION_CAPABILITIES = [
  "sessions.list",
  "sessions.list.bounded_catalog_v1",
  "sessions.read",
  "sessions.show",
];

function remoteAgent(id, sessionIndex) {
  return {
    id, name: id, displayName: id, sessionId: `session-${sessionIndex}`,
    provider: "codex", worktree: "/repo",
    runtimeBinding: {
      runtime: "hmux_managed_v1", source: "ssh", hostId: "remote-build",
      ...hostGeneration({ sessionId: `session-${sessionIndex}`, workspaceId: `workspace-${sessionIndex}` }),
    },
  };
}

function remoteEnvironment(root, remote) {
  return {
    PATH: `${remote.bin}:${process.env.PATH}`,
    DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
    DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
    DURE_SESSION_REQUEST_LOG: remote.requestLog,
  };
}

function requestedOperations(remote) {
  return readFileSync(remote.requestLog, "utf8").trim().split("\n")
    .map((line) => JSON.parse(line).operation).sort();
}

/** The place of the CONTINUES column in a row. */
const CONTINUES = 16;

function rowOf(stdout, sessionId) {
  return stdout.trim().split("\n").find((line) => line.startsWith(`${sessionId}\t`)).split("\t");
}

function localAgent(id) {
  return {
    id, name: id, displayName: id, sessionId: "session-1", provider: "codex", worktree: "/repo",
    runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration() },
  };
}

describe("dure ls recovery waits", () => {
  // 2h 10m and a margin for the listing itself, so the column is exact.
  const inTwoHoursTenMinutes = () => Date.now() + (2 * 60 + 10) * 60_000 + 30_000;

  it("shows when each waiting Agent continues, from the backend that lists it", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const resumeAtMs = inTwoHoursTenMinutes();
    const remote = installRemoteBackendFixture(root, [hmuxSession(1), hmuxSession(2)], {
      capabilities: [...SESSION_CAPABILITIES, RECOVERY_WAITS_CAPABILITY],
      results: {
        "agent_recovery.waits": {
          schemaVersion: 1,
          waits: [
            { agentId: "remote-agent-1", attemptId: "attempt-1", resumeAtMs },
            // An Agent no listed row names stays off the rows.
            { agentId: "agent-elsewhere", attemptId: "attempt-2", resumeAtMs },
          ],
        },
      },
    });
    writeRegistry(root, [remoteAgent("remote-agent-1", 1), remoteAgent("remote-agent-2", 2)]);
    const environment = remoteEnvironment(root, remote);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], environment);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], environment);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const sessions = JSON.parse(json.stdout).sessions;
    expect(sessions.map((session) => [session.sessionId, session.recoveryWaits])).toEqual([
      ["session-1", [{ agentId: "remote-agent-1", attemptId: "attempt-1", resumeAtMs }]],
      ["session-2", []],
    ]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect(table.stdout.split("\n")[0].split("\t")[CONTINUES]).toBe("CONTINUES");
    expect(rowOf(table.stdout, "session-1")[CONTINUES]).toBe("in 2h 10m");
    expect(rowOf(table.stdout, "session-2")[CONTINUES]).toBe("-");
    expect(requestedOperations(remote)).toEqual([
      "agent_recovery.waits", "agent_recovery.waits", "backend.release", "backend.release",
      "sessions.list", "sessions.list",
    ]);
  });

  it("says unknown, without asking, when the backend predates the list", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [hmuxSession(1), hmuxSession(2)]);
    writeRegistry(root, [remoteAgent("remote-agent-1", 1)]);
    const environment = remoteEnvironment(root, remote);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], environment);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], environment);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions.map((session) => session.recoveryWaits)).toEqual([null, null]);
    // Only a row that names an Agent has a wait to be unknown.
    expect(rowOf(table.stdout, "session-1")[CONTINUES]).toBe("unknown");
    expect(rowOf(table.stdout, "session-2")[CONTINUES]).toBe("-");
    expect(requestedOperations(remote)).toEqual([
      "backend.release", "backend.release", "sessions.list", "sessions.list",
    ]);
  });

  it("names the group of models whose limit stopped a terminal agent, and when it resets (#4621)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const resetsAtMs = inTwoHoursTenMinutes();
    const stopped = (index) => hmuxSession(index, { agentRuntimeState: { terminal_epoch: "terminal-1", revision: "2",
      observed_through_output_seq: "11", lifecycle: "running", activity: "waiting", attention: "error",
      attention_id: `attention-${index}`, source: "provider_event", turn_completed_count: "1" } });
    const limit = (index, overrides) => ({ agentId: `remote-agent-${index}`, terminalEpoch: "terminal-1",
      attentionId: `attention-${index}`, models: "Claude and GPT models", resetsAtMs, ...overrides });
    const remote = installRemoteBackendFixture(root, [1, 2, 3, 4, 5].map(stopped), {
      capabilities: [...SESSION_CAPABILITIES, RECOVERY_WAITS_CAPABILITY],
      results: { "agent_recovery.waits": { schemaVersion: 1, waits: [], limitsReached: [
        limit(1),
        // A backend that predates the group's name.
        limit(2, { models: undefined }),
        // An earlier error of this terminal, and one of an earlier terminal.
        limit(3, { attentionId: "attention-earlier" }),
        limit(4, { terminalEpoch: "terminal-0" }),
        // An entry this client can't read.
        limit(5, { resetsAtMs: "soon" }),
      ] } },
    });
    writeRegistry(root, [1, 2, 3, 4, 5].map((index) => remoteAgent(`remote-agent-${index}`, index)));
    const environment = remoteEnvironment(root, remote);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], environment);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], environment);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions.map(({ limitStop }) => limitStop)).toEqual([
      { models: "Claude and GPT models", resetsAtMs }, { models: null, resetsAtMs }, null, null, null,
    ]);
    expect([1, 2, 3, 4, 5].map((index) => rowOf(table.stdout, `session-${index}`)[CONTINUES])).toEqual([
      "no, Claude and GPT models limit resets in 2h 10m", "no, limit resets in 2h 10m", "-", "-", "-",
    ]);
  });

  it("asks this machine's running backend for plain dure ls", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-lsw-"));
    temporaryRoots.push(root);
    const hmux = installHmuxStub(root, [hmuxSession()]);
    writeRegistry(root, [localAgent("agent-local")]);
    const { profile, socketPath } = managedLocalCatalog(root, ["sessions.list", RECOVERY_WAITS_CAPABILITY]);
    const resumeAtMs = inTwoHoursTenMinutes();
    const backend = localBackendServer(profile, () => ({ schemaVersion: 1, waits: [
      { agentId: "agent-local", attemptId: "attempt-1", resumeAtMs },
    ] }));
    await listen(backend.server, socketPath);

    try {
      const result = await runSessionCliAsync(root, hmux, ["ls", "--json"]);

      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      const report = JSON.parse(result.stdout);
      expect(report.source.kind).toBe("local_hmux");
      expect(report.sessions[0].recoveryWaits).toEqual([
        { agentId: "agent-local", attemptId: "attempt-1", resumeAtMs },
      ]);
      expect(backend.requests.map((request) => request.operation).sort()).toEqual([
        "agent_recovery.waits",
        "backend.release",
      ]);
    } finally {
      await new Promise((resolve) => backend.server.close(resolve));
    }
  });

  it("starts no service for plain dure ls when this machine's backend is not running", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-lsw-"));
    temporaryRoots.push(root);
    const hmux = installHmuxStub(root, [hmuxSession()]);
    writeRegistry(root, [localAgent("agent-local")]);
    managedLocalCatalog(root, ["sessions.list", RECOVERY_WAITS_CAPABILITY]);

    const result = runSessionCli(root, hmux, ["ls", "--json"]);
    const table = runSessionCli(root, hmux, ["ls"]);

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(JSON.parse(result.stdout).sessions[0].recoveryWaits).toBeNull();
    expect(rowOf(table.stdout, "session-1")[CONTINUES]).toBe("unknown");
    expect(existsSync(join(root, "backend", "control-plane.json"))).toBe(false);
    expect(existsSync(join(root, "server.json"))).toBe(false);
  });

  it("reads each listed backend's own waits and never another backend's for it", async () => {
    const seen = [];
    const local = { profile: { id: "local" } };
    const collect = withRecoveryWaits(async (query) => ({
      kind: "dure.sessions.list",
      sessions: [{ clientProjection: { agents: [{ id: "agent-1" }] } }],
      backendId: query.backend?.profile?.id ?? null,
    }), {
      localBackend: local,
      readWaits: async (backend) => {
        seen.push(backend?.profile?.id ?? (backend?.error ? "error" : null));
        return backend?.profile ? { waits: [{ agentId: "agent-1", attemptId: "a", resumeAtMs: 1 }], limits: [] } : null;
      },
    });

    const remote = await collect({ backend: { profile: { id: "remote-build" } } });
    const failed = await collect({ backend: { error: new Error("unreachable") } });
    const plain = await collect({ backend: null });

    expect(seen).toEqual(["remote-build", "error", "local"]);
    expect(remote.sessions[0].recoveryWaits).toHaveLength(1);
    // A backend that could not be resolved is unknown, not this machine's.
    expect(failed.sessions[0].recoveryWaits).toBeNull();
    expect(plain.sessions[0].recoveryWaits).toHaveLength(1);
  });
});

describe("dure ls says which exited Sessions an Agent rests from", () => {
  const now = Date.UTC(2026, 11, 26);
  const row = (id, state, agents = []) => ({ sessionId: id, workspaceId: `w-${id}`,
    liveness: { state, observedAtMs: now }, clientProjection: { state: "current", agents: agents.map((agentId) => ({ id: agentId })) } });
  const terminal = { agentId: "agent-t", name: "worker", restingSinceMs: now - 51 * 3_600_000,
    session: { sessionId: "one", workspaceId: "w-one" } };
  const chat = { agentId: "agent-c", restingSinceMs: now - 60_000, session: { sessionId: "two" } };
  const profile = { id: "local", expected: { capabilities: ["agent_runtime.resting.list.v1"] } };
  const listed = (sessions, { agents = [terminal, chat], backend = { profile } } = {}) => {
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, agents } }));
    const collect = withRestingAgents(async () => ({ kind: "dure.sessions.list", sessions }), { localBackend: backend });
    return collect({ requestBackend }).then((report) => ({ requestBackend, resting: report.sessions.map((entry) => entry.resting) }));
  };

  it("by the Session its backend names, a Chat's by its ID alone", async () => {
    const { requestBackend, resting } = await listed([row("one", "exited"), row("two", "exited"),
      { ...row("one", "exited"), workspaceId: "other" }, row("four", "exited", ["agent-t"]), row("two", "alive")]);
    expect(resting).toEqual([{ agentId: "agent-t", name: "worker", sinceMs: terminal.restingSinceMs },
      { agentId: "agent-c", name: null, sinceMs: chat.restingSinceMs }, null, null, null]);
    expect(requestBackend).toHaveBeenCalledTimes(1);
    // More rest on a machine than the default bound of an answer holds.
    expect(requestBackend.mock.calls[0][2].maxResponseBytes).toBe(2 * 1024 * 1024);
  });

  it("asks nothing when no Session exited, and says nothing where the backend cannot", async () => {
    expect((await listed([row("one", "alive")])).requestBackend).not.toHaveBeenCalled();
    const older = await listed([row("one", "exited")], { backend: { profile: { id: "old", expected: { capabilities: [] } } } });
    expect(older.requestBackend).not.toHaveBeenCalled();
    expect(older.resting).toEqual([null]);
    expect((await listed([row("one", "exited")], { agents: [{ agentId: "agent-t" }] })).resting).toEqual([null]);
  });

  it("shows for how long in the LIVE column and names the Agent", () => {
    const session = { ...row("one", "exited"), provider: { id: "claude", pid: 1 }, chatRuntime: null, backendProjection: null,
      resting: { agentId: "agent-t", name: "worker", sinceMs: terminal.restingSinceMs } };
    const cells = sessionTableRow(session).split("\t");
    expect(cells[4]).toBe("resting 2d 3h");
    expect(cells[11]).toBe("worker");
  });
});

describe("dure ls says what each live Agent's latest turn ran on (#4181)", () => {
  const row = (id, agents, state = "alive", conversationId = null) => ({ sessionId: id,
    runtime: conversationId && { conversationIdentity: { conversationId } }, workspaceId: `w-${id}`, provider: { id: "claude", pid: 1 },
    liveness: { state, observedAtMs: 1 }, chatRuntime: null, backendProjection: null,
    clientProjection: { state: "current", agents: agents.map((agentId) => ({ id: agentId })) } });
  const entry = (agentId, model, selected = null) => ({ agentId, selected: { model: selected, effort: null },
    latestTurn: model && { model, effort: "high", atMs: 5 }, differs: selected !== null });
  const listed = async (sessions, { agents = [], capabilities = ["agent_runtime.turn_model.list.v1"] } = {}) => {
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, agents } }));
    const collect = withTurnModels(async () => ({ kind: "dure.sessions.list", sessions }),
      { localBackend: { profile: { id: "local", expected: { capabilities } } } });
    const report = await collect({ requestBackend });
    return { requestBackend, rows: report.sessions, cells: report.sessions.map((session) => sessionTableRow(session).split("\t").at(-1)) };
  };

  it("asks once for the Agents of live rows, and names the model an Agent is set to where another ran", async () => {
    const { requestBackend, rows, cells } = await listed(
      [row("one", ["agent-1"], "alive", "conversation-1"), row("two", ["agent-2"]), row("three", ["agent-3"]), row("four", ["agent-4"], "exited"), row("five", [])],
      { agents: [entry("agent-1", "claude-opus-5-6"), entry("agent-2", "claude-opus-5-6", "claude-fable-5-2"), entry("agent-3", null)] });
    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(requestBackend.mock.calls[0][1]).toMatchObject({ operation: "agent_runtime.turn_model.list",
      body: { schemaVersion: 1, agents: [
        { agentId: "agent-1", running: { sessionId: "one", conversationId: "conversation-1" } }, { agentId: "agent-2" }, { agentId: "agent-3" }] } });
    expect(rows[0].turnModels).toEqual([entry("agent-1", "claude-opus-5-6")]);
    expect(cells).toEqual(["claude-opus-5-6/high", "claude-opus-5-6/high (set to claude-fable-5-2)", "-", "-", "-"]);
  });

  it("leaves it to the backend which of two Sessions an Agent runs in, and never sends an unusable ID", async () => {
    const { requestBackend } = await listed([row("old", ["agent-1"], "alive", "conversation-old"),
      row("new", ["agent-1", null], "alive", "conversation-new")]);
    expect(requestBackend.mock.calls[0][1].body.agents).toEqual([{ agentId: "agent-1" }]);
  });

  it("says unknown where the backend cannot say, and asks nothing when no row names a live Agent", async () => {
    const older = await listed([row("one", ["agent-1"]), row("two", [])], { capabilities: [] });
    expect(older.requestBackend).not.toHaveBeenCalled();
    expect(older.rows.map(({ turnModels }) => turnModels)).toEqual([null, []]);
    expect(older.cells).toEqual(["unknown", "-"]);
    expect((await listed([row("one", ["agent-1"])], { agents: [{}] })).cells).toEqual(["unknown"]);
    expect((await listed([row("one", ["agent-1"], "exited")])).requestBackend).not.toHaveBeenCalled();
  });
});

describe("dure ls and dure inspect say that Claude stands at its folder question", () => {
  it("takes it from the Run's record on this machine's backend", async () => {
    const root = temporaryRoot();
    const receipt = trustGatedNativeReceipt();
    const launch = receipt.completed[1].evidence;
    launch.startup_gate.launch_prompt_carried = false;
    const { providerId: _provider, ...generation } = launch.session;
    const { terminalEpoch } = generation;
    // The Session that this Run launched, as its Host shows it.
    const session = hmuxSession(1, {
      session_id: generation.sessionId, workspace_id: generation.workspaceId, runner_principal: generation.runnerPrincipal,
      runner_instance: generation.runnerInstance, channel_epoch: generation.channelEpoch,
      host_instance_id: generation.hostInstanceId, terminal_epoch: terminalEpoch,
      workingDirectory: null, providerConversationIdentity: null,
      agentRuntimeState: { terminal_epoch: terminalEpoch, revision: "1", observed_through_output_seq: "11",
        lifecycle: "running", activity: "waiting", attention: "input_required", attention_id: "attention-1",
        input_reason: "terminal_dialog", source: "process_lifecycle", turn_completed_count: "0" },
    });
    const answers = (payload) => installHmuxStub(root, payload, {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_runtime_state_v1"] });
    const hmux = answers([session]);
    writeRegistry(root, [{ ...localAgent("agent-local"), sessionId: generation.sessionId,
      runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...generation } }]);
    const { profile, socketPath } = managedLocalCatalog(root, ["sessions.list", "agent_spawn.list", "agent_spawn.status"]);
    const backend = localBackendServer(profile, ({ operation }) => ({
      "agent_spawn.list": { schemaVersion: 1, nextCursor: null, runs: [{ agentId: "agent-local", operationId: receipt.operationId,
        name: "worker", providerId: "codex", workspaceId: generation.workspaceId, projectId: "project-1", launchState: receipt.state,
        createdAtMs: 1, updatedAtMs: 2 }] },
      "agent_spawn.status": { schemaVersion: 1, receipt },
    })[operation] ?? { schemaVersion: 1 });
    await listen(backend.server, socketPath);
    try {
      const json = await runSessionCliAsync(root, hmux, ["ls", "--json"]);
      expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
      const [row] = JSON.parse(json.stdout).sessions;
      expect(row.runtime.agentRuntimeState.inputReason).toBe("terminal_dialog");
      expect(row.folderQuestion).toEqual({ agentId: "agent-local", name: "agent-local", backendProfileId: "local" });
      const table = await runSessionCliAsync(root, hmux, ["ls"]);
      // The table shows the Session by its short ID (#2924).
      expect(rowOf(table.stdout, shortId(generation.sessionId))[8]).toBe("folder_question");
      expect(table.stdout).toContain("dure runs open agent-local --space SPACE --backend local");
      const shown = await runSessionCliAsync(root, answers(session), ["inspect", generation.sessionId, "--workspace", generation.workspaceId, "--json"]);
      expect(JSON.parse(shown.stdout).session.folderQuestion).toMatchObject({ agentId: "agent-local" });
    } finally {
      await new Promise((resolve) => backend.server.close(resolve));
    }
  });
});

describe("dure ls names the Agent of a live Session the app does not list (#1295)", () => {
  const LOOKUP_CAPABILITIES = [
    "sessions.list",
    NATIVE_SESSION_RESOLVE_CAPABILITY,
    "agent_runtime.projection.inspect",
    "agent_spawn.list",
  ];
  const AGENTS = 11;
  const ACCOUNT = 12;

  // A Run started without a window: the backend binds agent-run-2 to
  // session-2 and its Run record names it, while the app never registered it.
  function backendResults({ binding = {}, generation = {} } = {}) {
    const workspace = { workspaceId: "workspace-2", projectId: "project-1", rootPath: "/repo" };
    return {
      [NATIVE_SESSION_RESOLVE_CAPABILITY]: {
        schemaVersion: 1, sessionId: "session-2", complete: true,
        agents: [{ agentId: "agent-run-2", workspaceId: "workspace-2", bindingGeneration: 1 }],
      },
      "agent_runtime.projection.inspect": {
        schemaVersion: 1, state: "stable",
        receipt: {
          schemaVersion: 1, agentId: "agent-run-2", selectionRevision: 1, providerId: "codex",
          executionProfile: { kind: "credential_reference", reference_id: "acc-run-2", credential_generation: "generation-1" },
          authority: { interactionProfile: "native_cli", authority: {
            schemaVersion: 1, runnerPrincipal: "runner", runnerInstance: "runner-1", channelEpoch: "7",
            hostInstanceId: "host-1", terminalEpoch: "terminal-1", ...generation,
            runtimeWorkspaceId: "workspace-2",
            binding: { agentId: "agent-run-2", sessionId: "session-2", runtimeKindId: "runtime.hmux",
              credentialReferenceId: "acc-run-2", bindingGeneration: 1, ...binding },
          } },
        },
        projectionContext: {
          schemaVersion: 1, identity: { kind: "registered" },
          agent: { agentId: "agent-run-2", providerId: "codex", workspaceId: "workspace-2" },
          workspace, project: { projectId: "project-1", rootPath: "/repo" },
        },
      },
      "agent_spawn.list": {
        schemaVersion: 1, nextCursor: null,
        runs: [{ agentId: "agent-run-2", operationId: "spawn-run-2", name: "nightly-refit", providerId: "codex",
          workspaceId: "workspace-2", projectId: "project-1", launchState: "succeeded",
          createdAtMs: 1000, updatedAtMs: 2000 }],
      },
    };
  }

  // Plain dure ls on this machine: Hmux lists both Sessions, the app names
  // the Agent of session-1 only, and this machine's backend answers.
  async function listLocal(results, capabilities = LOOKUP_CAPABILITIES) {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1), hmuxSession(2)]);
    writeRegistry(root, [localAgent("agent-app")]);
    const { profile, socketPath } = managedLocalCatalog(root, capabilities);
    const backend = localBackendServer(profile, (request) => results[request.operation] ?? { schemaVersion: 1 });
    await listen(backend.server, socketPath);
    try {
      const json = await runSessionCliAsync(root, hmux, ["ls", "--json"]);
      const table = await runSessionCliAsync(root, hmux, ["ls"]);
      expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
      expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
      return {
        sessions: JSON.parse(json.stdout).sessions,
        table: table.stdout,
        operations: backend.requests.map((request) => request.operation),
      };
    } finally {
      await new Promise((resolve) => backend.server.close(resolve));
    }
  }

  it("names the Run and its account from the backend instead of - and unknown", async () => {
    const { sessions, table, operations } = await listLocal(backendResults());

    expect(sessions.map((session) => [session.sessionId, session.backendProjection])).toEqual([
      // The app names this row's Agent, so the backend is not asked.
      ["session-1", null],
      ["session-2", { state: "current",
        agents: [{ id: "agent-run-2", name: "nightly-refit", accountReference: "acc-run-2" }] }],
    ]);
    expect(rowOf(table, "session-1")[AGENTS]).toBe("agent-app");
    expect(rowOf(table, "session-2").slice(AGENTS, ACCOUNT + 1)).toEqual(["nightly-refit", "acc-run-2"]);
    expect(operations.filter((operation) => operation === NATIVE_SESSION_RESOLVE_CAPABILITY)).toHaveLength(2);
  });

  // The same facts as backendResults, as a backend that lists them answers.
  const listedAgent = (changes = {}) => ({
    agentId: "agent-run-2", name: "nightly-refit", workspaceId: "workspace-2",
    executionProfile: { kind: "credential_reference", reference_id: "acc-run-2", credential_generation: "generation-1" },
    credentialReferenceId: "acc-run-2",
    generation: { runnerPrincipal: "runner", runnerInstance: "runner-1", channelEpoch: "7",
      hostInstanceId: "host-1", terminalEpoch: "terminal-1" },
    ...changes,
  });

  it("names the Agents of all rows with one request where the backend lists them (#4264)", async () => {
    const byRow = await listLocal(backendResults());
    const { sessions, table, operations } = await listLocal({
      ...backendResults(),
      "agent_runtime.native_session.list": { schemaVersion: 1, sessions: [{ sessionId: "session-2", agents: [listedAgent()] }] },
    }, [...LOOKUP_CAPABILITIES, NATIVE_SESSION_LIST_CAPABILITY]);

    expect(sessions.map((session) => session.backendProjection))
      .toEqual(byRow.sessions.map((session) => session.backendProjection));
    expect(rowOf(table, "session-2").slice(AGENTS, ACCOUNT + 1)).toEqual(["nightly-refit", "acc-run-2"]);
    // Once per run, and nothing for one row alone.
    expect(operations.filter((operation) => operation === "agent_runtime.native_session.list")).toHaveLength(2);
    for (const operation of LOOKUP_CAPABILITIES.slice(1)) expect(operations).not.toContain(operation);
  });

  describe("with a backend that lists them", () => {
    const generation = listedAgent().generation;
    const row = (number, changes = {}) => ({
      sessionId: `session-${number}`, workspaceId: `workspace-${number}`, chatRuntime: null, runtime: { generation },
      liveness: { state: "alive", exactGeneration: true }, clientProjection: { state: "absent", agents: [] }, ...changes,
    });
    const listedWith = async (sessions, answer) => {
      const requestBackend = vi.fn(async (_profile, request) => ({ result: await answer(request) }));
      const readProjection = vi.fn(async () => ({ state: "absent", agents: [] }));
      const report = await withBackendProjections(async () => ({ kind: "dure.sessions.list", sessions }), {
        localBackend: { profile: { id: "local", transport: { kind: "local" },
          expected: { capabilities: [NATIVE_SESSION_LIST_CAPABILITY] } } },
        readProjection,
      })({ requestBackend });
      return { requestBackend, readProjection, projections: report.sessions.map((session) => session.backendProjection) };
    };

    it("asks for the rows the app names none for, 256 at a time", async () => {
      const rows = Array.from({ length: 300 }, (_, index) => row(index));
      const { requestBackend, readProjection, projections } = await listedWith(
        [row("named", { clientProjection: { state: "current", agents: [{ id: "agent-app" }] } }), ...rows],
        ({ body }) => ({ schemaVersion: 1, sessions: body.sessionIds.map((sessionId) => ({ sessionId, agents: [] })) }));
      expect(requestBackend.mock.calls.map(([, { body }]) => body.sessionIds.length)).toEqual([256, 44]);
      expect(projections).toEqual([null, ...rows.map(() => ({ state: "absent", agents: [] }))]);
      expect(readProjection).not.toHaveBeenCalled();
    });

    it("says null for a row it cannot say, and stale for an earlier runtime", async () => {
      const earlier = { ...generation, terminalEpoch: "terminal-0" };
      const { projections } = await listedWith([row(1), row(2), row(3), row(4)], () => ({ schemaVersion: 1, sessions: [
        { sessionId: "session-1", agents: [{ name: "no ID" }] },
        { sessionId: "session-2", agents: [listedAgent({ generation: earlier })] },
        { sessionId: "session-3", agents: [listedAgent({ workspaceId: "another-workspace" })] },
      ] }));
      expect(projections).toEqual([null, { state: "stale", agents: [expect.objectContaining({ id: "agent-run-2" })] },
        { state: "absent", agents: [] }, null]);
    });

    it("loses only the rows of a request that failed, and doesn't ask for them one by one", async () => {
      const rows = Array.from({ length: 257 }, (_, index) => row(index));
      const { readProjection, projections } = await listedWith(rows, ({ body }) => {
        if (body.sessionIds.length > 1) throw Object.assign(new Error("busy"), { code: "backend_busy" });
        return { schemaVersion: 1, sessions: body.sessionIds.map((sessionId) => ({ sessionId, agents: [] })) };
      });
      expect(projections).toEqual([...rows.slice(1).map(() => null), { state: "absent", agents: [] }]);
      expect(readProjection).not.toHaveBeenCalled();
    });

    it("says ambiguous when two Agents are bound to one runtime", async () => {
      const { projections } = await listedWith([row(2)], () => ({ schemaVersion: 1,
        sessions: [{ sessionId: "session-2", agents: [listedAgent(), listedAgent({ agentId: "agent-run-3" })] }] }));
      expect(projections).toMatchObject([{ state: "ambiguous", agents: [{ id: "agent-run-2" }, { id: "agent-run-3" }] }]);
    });
  });

  it("keeps the account unknown when the backend bound the Agent to an earlier runtime", async () => {
    const { sessions, table } = await listLocal(backendResults({ generation: { terminalEpoch: "terminal-0" } }));

    expect(sessions[1].backendProjection.state).toBe("stale");
    expect(rowOf(table, "session-2").slice(AGENTS, ACCOUNT + 1)).toEqual(["nightly-refit", "unknown"]);
  });

  it("names no Agent whose current runtime the backend moved to another Session", async () => {
    const { sessions, table } = await listLocal(backendResults({ binding: { sessionId: "session-9" } }));

    expect(sessions[1].backendProjection).toEqual({ state: "absent", agents: [] });
    expect(rowOf(table, "session-2").slice(AGENTS, ACCOUNT + 1)).toEqual(["-", "unknown"]);
  });

  it("asks nothing more of a backend that predates the lookup", async () => {
    const { sessions, table, operations } = await listLocal(backendResults(), ["sessions.list"]);

    expect(sessions.map((session) => session.backendProjection)).toEqual([null, null]);
    expect(rowOf(table, "session-2").slice(AGENTS, ACCOUNT + 1)).toEqual(["-", "unknown"]);
    // Per run: its release, and the one listing that names a Chat runtime
    // running in a row (#1791); no per-row lookup.
    expect(operations.sort()).toEqual(["backend.release", "backend.release", "sessions.list", "sessions.list"]);
  });

  it("asks nothing more of a backend reached over SSH", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [hmuxSession(1), hmuxSession(2)], {
      capabilities: [...SESSION_CAPABILITIES, ...LOOKUP_CAPABILITIES.slice(1)],
      results: backendResults(),
    });
    writeRegistry(root, [remoteAgent("remote-agent-1", 1)]);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], remoteEnvironment(root, remote));

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions.map((session) => session.backendProjection)).toEqual([null, null]);
    expect(requestedOperations(remote)).toEqual(["backend.release", "sessions.list"]);
  });

  it("reads only live rows the app names none for, from a backend on this machine", async () => {
    const row = (sessionId, state, agents = []) => ({
      sessionId, liveness: { state }, clientProjection: { state: agents.length ? "current" : "absent", agents },
    });
    const read = [];
    const collect = withBackendProjections(async () => ({
      kind: "dure.sessions.list",
      sessions: [row("named", "alive", [{ id: "agent-app" }]), row("exited", "exited"), row("headless", "alive")],
    }), {
      localBackend: { profile: { id: "local", transport: { kind: "local" } } },
      readProjection: async (backend, session) => {
        read.push([backend.profile.id, session.sessionId]);
        return { state: "current", agents: [{ id: "agent-run", accountReference: "acc-1" }] };
      },
    });

    const selected = await collect({ backend: { profile: { id: "dev", transport: { kind: "local" } } } });
    const remote = await collect({ backend: { profile: { id: "remote-build", transport: { kind: "ssh" } } } });
    const failed = await collect({ backend: { error: new Error("unreachable") } });
    await collect({ backend: null });

    expect(read).toEqual([["dev", "headless"], ["local", "headless"]]);
    expect(selected.sessions.map((session) => session.backendProjection?.agents[0].id ?? null))
      .toEqual([null, null, "agent-run"]);
    // Neither a backend reached over SSH nor one that could not be resolved
    // is asked, and the latter is not this machine's either.
    expect(remote.sessions.map((session) => session.backendProjection)).toEqual([null, null, null]);
    expect(failed.sessions.map((session) => session.backendProjection)).toEqual([null, null, null]);
  });

  it("says when recovery continues an Agent only the backend names", async () => {
    const collect = withRecoveryWaits(withBackendProjections(async () => ({
      kind: "dure.sessions.list",
      sessions: [{ sessionId: "headless", liveness: { state: "alive" }, clientProjection: { state: "absent", agents: [] } }],
    }), {
      readProjection: async () => ({ state: "current", agents: [{ id: "agent-run", accountReference: "acc-1" }] }),
    }), {
      readWaits: async () => ({ waits: [{ agentId: "agent-run", attemptId: "attempt-1", resumeAtMs: 1 }], limits: [] }),
    });

    const report = await collect({ backend: { profile: { id: "local", transport: { kind: "local" } } } });

    expect(report.sessions[0].recoveryWaits).toEqual([{ agentId: "agent-run", attemptId: "attempt-1", resumeAtMs: 1 }]);
  });
});

describe("dure ls shows what a Chat runtime's Agent is doing (#1791)", () => {
  const ACTIVITY = 8;
  const AGENTS = 11;
  const ACCOUNT = 12;
  // The Host of a Chat runtime's Session is never told a turn started: it
  // reads waiting while the runtime's conversation says it works.
  const hostWaiting = {
    terminal_epoch: "terminal-1",
    revision: "1",
    observed_through_output_seq: "11",
    lifecycle: "running",
    activity: "waiting",
    attention: "none",
    attention_id: null,
    source: "process_lifecycle",
    turn_completed_count: "0",
  };
  const chatRuntime = (overrides = {}) => ({
    agentId: "agent-chat-2",
    interactionSessionId: "interaction-chat-2",
    lifecycle: "running",
    activity: "working",
    attention: "none",
    timelineEpoch: "timeline-chat-2",
    turnCompletedSequence: "4",
    executionProfile: { kind: "credential_reference", reference_id: "acc-chat", credential_generation: "generation-1" },
    ...overrides,
  });
  const chatSession = (runtime = chatRuntime()) =>
    hmuxSession(2, { provider_id: "claude", agentRuntimeState: hostWaiting, chatRuntime: runtime });

  it("shows a quiet hour from a live Chat turn alone", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const quietSinceMs = Date.now() - 83 * 60_000;
    const remote = installRemoteBackendFixture(root, [
      {}, { activity: "waiting" }, { attention: "input_required" }, { backgroundWork: true },
      { quietSinceMs: "bad" }, { compactingSinceMs: quietSinceMs },
    ].map((overrides, index) => hmuxSession(index + 1, {
      chatRuntime: chatRuntime({ agentId: `chat-${index}`, quietSinceMs, ...overrides }),
    })));
    const env = remoteEnvironment(root, remote);
    const args = ["ls", "--backend", "remote-build"];
    expect(runSessionCli(root, hmux, args, env).stdout.match(/no output for 1h 23m/gu)).toHaveLength(1);
    const { sessions } = JSON.parse(runSessionCli(root, hmux, [...args, "--json"], env).stdout);
    expect(sessions.map(row => row.chatRuntime.quietSinceMs))
      .toEqual([quietSinceMs, undefined, undefined, undefined, undefined, undefined]);
  });

  it("reads the turn and the account from a backend listing, in its one request", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [hmuxSession(1), chatSession()]);

    const env = remoteEnvironment(root, remote);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const row = rowOf(table.stdout, "session-2");
    expect([row[ACTIVITY], row[AGENTS], row[ACCOUNT]]).toEqual(["working", "agent-chat-2", "acc-chat"]);
    // A terminal row keeps its Host's state and its unknown account.
    expect(rowOf(table.stdout, "session-1")[ACCOUNT]).toBe("unknown");
    const sessions = JSON.parse(json.stdout).sessions;
    expect(sessions[0].chatRuntime).toBeNull();
    expect(sessions[1].chatRuntime).toEqual({
      agentId: "agent-chat-2",
      name: null,
      interactionSessionId: "interaction-chat-2",
      timelineEpoch: "timeline-chat-2",
      lifecycle: "running",
      activity: "working",
      attention: "none",
      attentionId: null,
      turnFailure: null,
      reasonCode: null,
      reasonCheck: null,
      limitResetsAtMs: null,
      limitModels: null,
      turnCompletedSequence: "4",
      accountReference: "acc-chat",
    });
    // The Host's own observation is kept beside it.
    expect(sessions[1].runtime.agentRuntimeState.activity).toBe("waiting");
    expect(requestedOperations(remote)).toEqual([
      "backend.release", "backend.release", "sessions.list", "sessions.list",
    ]);
  });

  it("names a Chat runtime's Agent by the name its backend records, as it names a terminal Run (#2003)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [
      chatSession(chatRuntime({ name: "lead-remote" })),
      // A backend that predates the name, and one whose name is not text.
      hmuxSession(3, { provider_id: "claude", chatRuntime: chatRuntime({ agentId: "agent-chat-3" }) }),
      hmuxSession(4, { provider_id: "claude", chatRuntime: chatRuntime({ agentId: "agent-chat-4", name: 4 }) }),
    ]);

    const env = remoteEnvironment(root, remote);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect(["session-2", "session-3", "session-4"].map((id) => rowOf(table.stdout, id)[AGENTS]))
      .toEqual(["lead-remote", "agent-chat-3", "agent-chat-4"]);
    expect(JSON.parse(json.stdout).sessions.map((session) => session.chatRuntime.name))
      .toEqual(["lead-remote", null, null]);
  });

  it("shows the attention a Chat turn waits on and the provider's own sign-in", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [chatSession(chatRuntime({
      activity: "waiting",
      attention: "approval_required",
      attentionId: "permission-1",
      executionProfile: { kind: "provider_default" },
    }))]);

    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], remoteEnvironment(root, remote));

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const row = rowOf(table.stdout, "session-2");
    expect([row[ACTIVITY], row[ACCOUNT]]).toEqual(["approval_required", "provider_default"]);
  });

  it("says that a Chat agent stopped at its provider's limit and when the limit resets (#2672)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    // Two hours and ten minutes ahead, and half a minute for the run itself.
    const resetsAtMs = Date.now() + (2 * 60 + 10) * 60_000 + 30_000;
    const failed = (index, overrides) => hmuxSession(index, {
      provider_id: "claude",
      chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, activity: "waiting", attention: "error",
        attentionId: `failed-${index}`, ...overrides }),
    });
    const remote = installRemoteBackendFixture(root, [
      failed(1, { turnFailure: "rate_limit", limitResetsAtMs: resetsAtMs }),
      // Recovery continues this one, which its own wait says.
      failed(2, { turnFailure: "rate_limit", limitResetsAtMs: resetsAtMs }),
      failed(3, { turnFailure: "usage_limit", limitResetsAtMs: 1, limitModels: "Gemini Models" }),
      // No reset anything names, another failure, and a backend that predates both.
      failed(4, { turnFailure: "rate_limit" }),
      failed(5, { turnFailure: "context_window_exceeded" }),
      failed(6, {}),
      // A reason or reset this client can't read, and one beside no error.
      failed(7, { turnFailure: "quota_v9", limitResetsAtMs: "soon" }),
      failed(8, { attention: "none", attentionId: undefined, turnFailure: "rate_limit", limitResetsAtMs: resetsAtMs }),
    ], {
      capabilities: [...SESSION_CAPABILITIES, RECOVERY_WAITS_CAPABILITY],
      results: {
        "agent_recovery.waits": { schemaVersion: 1, waits: [
          { agentId: "agent-chat-2", attemptId: "attempt-2", resumeAtMs: resetsAtMs },
        ] },
      },
    });
    const env = remoteEnvironment(root, remote);

    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const shown = [1, 2, 3, 4, 5, 6, 7, 8].map((index) => {
      const row = rowOf(table.stdout, `session-${index}`);
      return [row[ACTIVITY], row[CONTINUES]];
    });
    expect(shown).toEqual([
      ["error:rate_limit", "no, limit resets in 2h 10m"],
      ["error:rate_limit", "in 2h 10m"],
      ["error:usage_limit", "no, Gemini Models limit has reset"],
      ["error:rate_limit", "-"],
      ["error:context_window_exceeded", "-"],
      ["error", "-"],
      ["error", "-"],
      ["waiting", "-"],
    ]);
    expect(JSON.parse(json.stdout).sessions.map(({ chatRuntime: chat }) => [chat.turnFailure, chat.limitResetsAtMs]))
      .toEqual([
        ["rate_limit", resetsAtMs], ["rate_limit", resetsAtMs], ["usage_limit", 1], ["rate_limit", null],
        ["context_window_exceeded", null], [null, null], [null, null], [null, null],
      ]);
    expect(JSON.parse(json.stdout).sessions.slice(0, 4).map(({ limitStop }) => limitStop)).toEqual([
      { models: null, resetsAtMs }, null, { models: "Gemini Models", resetsAtMs: 1 }, null,
    ]);
  });

  it("says why a Chat's prompt waits for its own login, in the words a Resume uses, and only for a code it knows (#2662)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const waiting = (index, overrides) => hmuxSession(index, {
      provider_id: "claude", agentRuntimeState: hostWaiting,
      chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, name: `chat-${index}`, activity: "waiting",
        attention: "error", attentionId: `login:runtime-${index}:message-${index}`, ...overrides }),
    });
    const remote = installRemoteBackendFixture(root, [
      // Claude's code, and Codex's.
      waiting(1, { reasonCode: "claude_conversation_credential_unavailable" }),
      waiting(2, { reasonCode: "codex_app_server_credential_stale" }),
      // A code this client doesn't know, and a backend that names none.
      waiting(3, { reasonCode: "provider_login_v9" }),
      waiting(4, {}),
      // A code beside no error.
      waiting(5, { activity: "working", attention: "none", attentionId: undefined,
        reasonCode: "codex_app_server_credential_stale" }),
      // A login that can't be used for a check of its account's folder, and
      // a check this client doesn't word.
      waiting(6, { reasonCode: "managed_provider_credential_unavailable",
        reasonCheck: "provider_account_login_untrusted" }),
      waiting(7, { reasonCode: "managed_provider_credential_unavailable", reasonCheck: "provider_account_login_v9" }),
    ]);
    const env = remoteEnvironment(root, remote);

    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect([1, 2, 3, 4, 5, 6, 7].map((index) => rowOf(table.stdout, `session-${index}`)[ACTIVITY]))
      .toEqual(["signed_out", "signed_out", "error", "error", "working", "signed_out", "signed_out"]);
    const notices = table.stdout.split("\n").filter((line) => line.includes("signed in again"));
    expect(notices).toEqual([
      "chat-1 is waiting for its account to be signed in again, and a message sent to it waits behind the prompt " +
        "it has queued. The session's account can't be used on this backend: its folder is missing from the " +
        "accounts in this backend's Dure home, or the account isn't registered here.",
      "chat-2 is waiting for its account to be signed in again, and a message sent to it waits behind the prompt " +
        "it has queued. The session's provider runs on another account folder than the one the session names.",
      "chat-6 is waiting for its account to be signed in again, and a message sent to it waits behind the prompt " +
        "it has queued. The session's account can't be used on this backend: its sign-in is not a private file of " +
        "this user, a link for example, so remove the account and add it again.",
      "chat-7 is waiting for its account to be signed in again, and a message sent to it waits behind the prompt " +
        "it has queued. The session's account can't be used on this backend: its folder is missing from the " +
        "accounts in this backend's Dure home, or the account isn't registered here.",
    ]);
    // The table never prints a code.
    expect(table.stdout).not.toContain("credential_");
    expect(table.stdout).not.toContain("provider_login_v9");
    expect(table.stdout).not.toContain("provider_account_login");
    const chats = JSON.parse(json.stdout).sessions.map(({ chatRuntime: chat }) => chat);
    expect(chats.map((chat) => [chat.activity, chat.attention, chat.attentionId, chat.reasonCode])).toEqual([
      ["waiting", "error", "login:runtime-1:message-1", "claude_conversation_credential_unavailable"],
      ["waiting", "error", "login:runtime-2:message-2", "codex_app_server_credential_stale"],
      ["waiting", "error", "login:runtime-3:message-3", null],
      ["waiting", "error", "login:runtime-4:message-4", null],
      ["working", "none", null, null],
      ["waiting", "error", "login:runtime-6:message-6", "managed_provider_credential_unavailable"],
      ["waiting", "error", "login:runtime-7:message-7", "managed_provider_credential_unavailable"],
    ]);
    expect(chats.map((chat) => chat.reasonCheck))
      .toEqual([null, null, null, null, null, "provider_account_login_untrusted", null]);
  });

  it("shows a Chat agent's background work after its turn as a terminal agent's (#2723)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const chat = (index, overrides) => hmuxSession(index, {
      provider_id: "claude", agentRuntimeState: hostWaiting,
      chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, ...overrides }),
    });
    const remote = installRemoteBackendFixture(root, [
      chat(1, { backgroundWork: true }),
      // Its provider says nothing runs, it can't say, or the backend predates the field.
      chat(2, { activity: "waiting", backgroundWork: false }),
      chat(3, { activity: "waiting" }),
      // Background work rides only beside working, as on a terminal row.
      chat(4, { activity: "waiting", backgroundWork: true }),
      chat(5, { backgroundWork: "yes" }),
    ]);
    const env = remoteEnvironment(root, remote);

    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect([1, 2, 3, 4, 5].map((index) => rowOf(table.stdout, `session-${index}`)[ACTIVITY]))
      .toEqual(["waiting+background", "waiting", "waiting", "waiting", "working"]);
    expect(JSON.parse(json.stdout).sessions.map(({ chatRuntime: chat }) => [chat.activity, chat.backgroundWork]))
      .toEqual([["working", true], ["waiting", false], ["waiting", undefined], ["waiting", undefined],
        ["working", undefined]]);
  });

  it("says how many messages wait in a Chat's queue and for how long, in the column terminal rows use (#4189)", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const sinceMs = Date.now() - 12 * 60_000;
    const chat = (index, queuedInputs) => hmuxSession(index, {
      provider_id: "claude", chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, queuedInputs }),
    });
    const remote = installRemoteBackendFixture(root, [
      chat(1, { count: 2, sinceMs }),
      // Nothing waits, or the backend predates the field; and a malformed one.
      chat(2),
      chat(3, { count: "2", sinceMs }),
    ]);
    const env = remoteEnvironment(root, remote);

    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const HELD = table.stdout.split("\n")[0].split("\t").indexOf("HELD");
    const held = [1, 2, 3].map((index) => rowOf(table.stdout, `session-${index}`)[HELD]);
    expect(held[0]).toMatch(/^2 for 1[12]m \d+s$/);
    expect(held.slice(1)).toEqual(["-", "-"]);
    expect(JSON.parse(json.stdout).sessions.map(({ chatRuntime: chat }) => chat.queuedInputs))
      .toEqual([{ count: 2, sinceMs }, undefined, undefined]);
    expect(requestedOperations(remote).filter((operation) => operation !== "backend.release"))
      .toEqual(["sessions.list", "sessions.list"]);
  });

  it("marks a Chat wait from two hours, independently of queue progress or terminal drafts", () => {
    const hour = 3_600_000;
    const liveness = { observedAtMs: 36 * hour };
    const oldest = { count: 2, sinceMs: 33 * hour };
    const next = { count: 1, sinceMs: 34 * hour };
    const chat = (queuedInputs) => heldColumn({ liveness, chatRuntime: { queuedInputs } });
    expect(chat(oldest)).toBe("2 for 3h 0m (long wait)");
    expect(chat(next)).toBe("1 for 2h 0m (long wait)");
    expect(chat({ ...next, turnCompletedWhileWaiting: true }))
      .toBe("1 for 2h 0m (long wait, still queued after turn)");
    expect(chat({ ...next, sinceMs: next.sinceMs + 1 })).toBe("1 for 1h 59m");
    expect(heldColumn({ liveness, heldPrompts: oldest })).toBe("2 for 3h 0m");
  });

  it("shows a finished turn beside a continuing Chat wait only when the host observed it", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const queued = { count: 2, sinceMs: Date.now() - 20 * 60_000 };
    const marked = { ...queued, turnCompletedWhileWaiting: true };
    const longWait = { count: 120, sinceMs: Date.now() - 32 * 3_600_000 };
    const chat = (index, queuedInputs, overrides = {}) => hmuxSession(index, {
      provider_id: "claude",
      chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, queuedInputs, ...overrides }),
    });
    const remote = installRemoteBackendFixture(root, [
      chat(1, marked),
      chat(2, queued), // A long turn or an older backend.
      chat(3, { ...queued, turnCompletedWhileWaiting: "true" }),
      chat(4, marked, { lifecycle: "starting" }),
      chat(5, marked, { turnCompletedSequence: "0" }),
      chat(6, longWait, { turnCompletedSequence: "0" }),
    ]);
    const env = remoteEnvironment(root, remote);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], env);
    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], env);
    expect(table.status, table.stderr).toBe(0);
    expect(json.status, json.stderr).toBe(0);
    const held = table.stdout.split("\n")[0].split("\t").indexOf("HELD");
    expect(rowOf(table.stdout, "session-1")[held]).toMatch(/^2 for 20m \d+s \(still queued after turn\)$/);
    for (const index of [2, 3, 4, 5]) {
      expect(rowOf(table.stdout, `session-${index}`)[held]).toMatch(/^2 for 20m \d+s$/);
    }
    expect(rowOf(table.stdout, "session-6")[held]).toBe("120 for 1d 8h (long wait)");
    expect(JSON.parse(json.stdout).sessions.map(({ chatRuntime }) => chatRuntime.queuedInputs))
      .toEqual([marked, queued, queued, queued, queued, longWait]);
  });

  it("keeps the Host's state when the Chat runtime is malformed or the Session is not live", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [
      chatSession(chatRuntime({ activity: "busy" })),
      hmuxSession(3, {
        health: "exited", manifestLifecycle: "exited", effectiveLifecycle: "exited", lifecycle: "exited",
        chatRuntime: chatRuntime(),
      }),
    ]);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], remoteEnvironment(root, remote));

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions.map((session) => session.chatRuntime)).toEqual([null, null]);
  });

  // Plain dure ls on this machine: Hmux lists the app's session-1 and
  // unnamed live sessions 2..last; this machine's backend runs a Chat
  // runtime in each of those.
  async function listChatRuntimesLocally(last) {
    const root = temporaryRoot();
    const unnamed = Array.from({ length: last - 1 }, (_, index) => index + 2);
    const hmux = installHmuxStub(root, [
      hmuxSession(1), ...unnamed.map((index) => hmuxSession(index, { provider_id: "claude" })),
    ]);
    writeRegistry(root, [localAgent("agent-app")]);
    const { profile, socketPath } = managedLocalCatalog(root, [
      ...SESSION_CAPABILITIES, NATIVE_SESSION_RESOLVE_CAPABILITY,
    ]);
    const backend = localBackendServer(profile, (request) => request.operation === "sessions.list"
      ? { schemaVersion: 1, complete: true, sessions: unnamed.map((index) => hmuxSession(index, {
        provider_id: "claude", chatRuntime: chatRuntime({ agentId: `agent-chat-${index}`, name: `chat-${index}` }),
      })) }
      : { schemaVersion: 1 });
    await listen(backend.server, socketPath);
    try {
      const table = await runSessionCliAsync(root, hmux, ["ls"]);
      expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
      return { table: table.stdout, requests: backend.requests, unnamed };
    } finally {
      await new Promise((resolve) => backend.server.close(resolve));
    }
  }

  it("asks this machine's backend once for the live rows the app names none for on plain dure ls", async () => {
    const { table, requests } = await listChatRuntimesLocally(2);

    const row = rowOf(table, "session-2");
    expect([row[ACTIVITY], row[AGENTS], row[ACCOUNT]]).toEqual(["working", "chat-2", "acc-chat"]);
    const listed = requests.filter((request) => request.operation === "sessions.list");
    expect(listed.map((request) => request.body.prioritized)).toEqual([
      [{ sessionId: "session-2", workspaceId: "workspace-2" }],
    ]);
    // A row its Chat runtime names needs no terminal binding lookup.
    expect(requests.map((request) => request.operation)).not.toContain(NATIVE_SESSION_RESOLVE_CAPABILITY);
  });

  it("reads many Chat runtimes in that one request, past the backend's 16 concurrent requests", async () => {
    const { table, requests, unnamed } = await listChatRuntimesLocally(21);

    expect(unnamed.map((index) => rowOf(table, `session-${index}`)[ACTIVITY])).toEqual(unnamed.map(() => "working"));
    expect(requests.map((request) => request.operation).sort()).toEqual(["backend.release", "sessions.list"]);
  });

  it("asks only for a Hmux listing of this machine", async () => {
    const report = (kind) => ({
      kind: "dure.sessions.list", source: { kind }, sessions: [{ sessionId: "chat" }],
    });
    const attached = [];
    const stage = (kind, localBackend = { profile: { id: "local" } }) => withChatRuntimes(async () => report(kind), {
      localBackend,
      attach: async (sessions, backend) => {
        attached.push([backend.profile.id, sessions.map((session) => session.sessionId)]);
        return sessions.map((session) => ({ ...session, chatRuntime: { agentId: "agent-chat" } }));
      },
    });

    const local = await stage("local_hmux")({});
    // A listing through a backend carries what that backend runs.
    await stage("backend_profile")({ backend: { profile: { id: "local" } } });
    await stage("local_hmux")({ backend: { profile: { id: "dev" } } });
    await stage("local_hmux", null)({});

    expect(attached).toEqual([["local", ["chat"]]]);
    expect(local.sessions[0].chatRuntime).toEqual({ agentId: "agent-chat" });
  });

  it("takes a Chat runtime only for a live row the app names none for, on the generation listed", async () => {
    const generation = { runnerPrincipal: "runner", runnerInstance: "runner-1", channelEpoch: "7",
      hostInstanceId: "host-1", terminalEpoch: "terminal-1" };
    const row = (sessionId, { state = "alive", agents = [], terminalEpoch = "terminal-1" } = {}) => ({
      sessionId, workspaceId: `workspace-${sessionId}`, liveness: { state },
      clientProjection: { state: agents.length ? "current" : "absent", agents },
      runtime: { generation: { ...generation, terminalEpoch } },
    });
    const sessions = [
      row("named", { agents: [{ id: "agent-app" }] }),
      row("exited", { state: "exited" }),
      row("chat"),
      row("successor"),
    ];
    const queries = [];
    const collect = async (query) => {
      queries.push(query);
      return {
        kind: "dure.sessions.list",
        sessions: ["named", "exited", "chat", "successor"].map((sessionId) => ({
          ...row(sessionId, { terminalEpoch: sessionId === "successor" ? "terminal-2" : "terminal-1" }),
          chatRuntime: { agentId: `agent-${sessionId}` },
        })),
      };
    };

    const attached = await attachChatRuntimes(sessions, { profile: { id: "local" } }, { collect, deadlineMs: 50 });

    expect(attached.map((session) => session.chatRuntime?.agentId ?? null)).toEqual([null, null, "agent-chat", null]);
    expect(queries).toHaveLength(1);
    expect(queries[0]).toMatchObject({
      action: "list", backend: { profile: { id: "local" } }, deadlineMs: 50,
      prioritized: [
        { sessionId: "chat", workspaceId: "workspace-chat" },
        { sessionId: "successor", workspaceId: "workspace-successor" },
      ],
    });
    // A backend that cannot say leaves the rows as they are.
    const failed = await attachChatRuntimes(sessions, { profile: { id: "local" } }, {
      collect: async () => ({ kind: "dure.sessions.error" }),
    });
    expect(failed).toEqual(sessions);
  });
});

describe("dure ls and dure inspect say which Dure each session's Host runs (#2694)", () => {
  const INSTALLED = "0.2.149+ee732dded90f";
  const OLDER = "0.2.136+f384a6bb3981";

  it("lists each Host's version and marks the live ones off the installed build", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { host_build_version: OLDER }),
      hmuxSession(2, { host_build_version: INSTALLED }),
    ], { installedBuildId: INSTALLED });

    const json = runSessionCli(root, hmux, ["ls", "--json"]);
    const table = runSessionCli(root, hmux, ["ls"]);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions.map((session) => [session.sessionId, session.hostBuild]))
      .toEqual([
        ["session-1", {
          id: OLDER, version: "0.2.136", installedId: INSTALLED, installedVersion: "0.2.149", state: "older",
        }],
        ["session-2", {
          id: INSTALLED, version: "0.2.149", installedId: INSTALLED, installedVersion: "0.2.149", state: "current",
        }],
      ]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, ...rest] = table.stdout.trim().split("\n");
    const host = header.split("\t").indexOf("HOST");
    expect(rowOf(table.stdout, "session-1")[host]).toBe("0.2.136 (older)");
    expect(rowOf(table.stdout, "session-2")[host]).toBe("0.2.149");
    expect(rest).toContain(
      "1 live session runs a Host other than the installed Dure 0.2.149 (HOST). " +
        "A Host keeps the build it started with, and its bugs, until its session moves to a new Host. " +
        "Preview moving an agent, between its turns where its backend can, " +
          "and add --confirm-restart to do what the preview says: " +
          "dure hmux rehost --name <project/agent>",
    );
  });

  it("says nothing more when every live Host runs the installed build", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [
      hmuxSession(1, { host_build_version: INSTALLED }),
      // An exited session keeps no Host to move.
      hmuxSession(2, {
        host_build_version: OLDER, lifecycle: "exited", manifestLifecycle: "exited",
        effectiveLifecycle: "exited", health: "exited", providerConversationIdentity: null,
      }),
    ], { installedBuildId: INSTALLED });

    const table = runSessionCli(root, hmux, ["ls"]);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    expect(table.stdout).not.toContain("live session");
  });

  it.each([["inspect"], ["sessions", "show"]])("names the Agent to move through %j", (...command) => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, hmuxSession(1, { host_build_version: OLDER }), {
      installedBuildId: INSTALLED,
    });
    writeRegistry(root, [{ ...localAgent("worker"), project: "dure" }]);

    const json = runSessionCli(root, hmux, [...command, "session-1", "--workspace", "workspace-1", "--json"]);
    const text = runSessionCli(root, hmux, [...command, "session-1", "--workspace", "workspace-1"]);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).session.hostBuild).toMatchObject({
      version: "0.2.136", installedVersion: "0.2.149", state: "older",
    });
    expect(text.status, `${text.stdout}\n${text.stderr}`).toBe(0);
    expect(text.stdout).toContain("\t0.2.136 (older)\t");
    expect(text.stdout).toMatch(
      /\n1 live session runs a Host other than the installed Dure 0\.2\.149 \(HOST\)\. .* Preview moving an agent, between its turns where its backend can, and add --confirm-restart to do what the preview says: dure hmux rehost --name dure\/worker\n/,
    );
  });

  it("still inspects a session when Hmux does not name its installed build", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, hmuxSession(1, { host_build_version: OLDER }));

    const json = runSessionCli(root, hmux, ["inspect", "session-1", "--workspace", "workspace-1", "--json"]);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).session.hostBuild).toMatchObject({
      version: "0.2.136", installedId: null, state: "unknown",
    });
  });

  it("gives a backend's rows their Host version without guessing which build it installs", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, { error: "must not execute" }, { status: 77 });
    const remote = installRemoteBackendFixture(root, [hmuxSession(1, { host_build_version: OLDER })]);
    const environment = remoteEnvironment(root, remote);

    const json = runSessionCli(root, hmux, ["ls", "--backend", "remote-build", "--json"], environment);
    const table = runSessionCli(root, hmux, ["ls", "--backend", "remote-build"], environment);

    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(JSON.parse(json.stdout).sessions[0].hostBuild).toMatchObject({ version: "0.2.136", state: "unknown" });
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const host = table.stdout.split("\n")[0].split("\t").indexOf("HOST");
    expect(rowOf(table.stdout, "session-1")[host]).toBe("0.2.136");
    expect(table.stdout).not.toContain("live session");
  });

  it("marks this machine's rows in --all-backends when no backend is configured", () => {
    const root = temporaryRoot();
    const hmux = installHmuxStub(root, [hmuxSession(1, { host_build_version: OLDER })], {
      installedBuildId: INSTALLED,
    });

    const table = runSessionCli(root, hmux, ["ls", "--all-backends"]);

    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, row, ...notices] = table.stdout.trim().split("\n");
    expect(row.split("\t")[header.split("\t").indexOf("HOST")]).toBe("0.2.136 (older)");
    expect(notices).toContainEqual(
      expect.stringMatching(/^1 live session runs a Host other than the installed Dure 0\.2\.149 \(HOST\)\./),
    );
  });

  it("skips chat-runtime and backend-projection lookups for local-shell rows and bounds projection concurrency", async () => {
    const shell = {
      sessionId: "managed_shell_1",
      workspaceId: "dure-local-shells-v1",
      provider: { id: "local-shell" },
      liveness: { state: "alive", exactGeneration: true },
      clientProjection: { state: "absent", agents: [] },
      chatRuntime: null,
      runtime: { generation: { runnerPrincipal: "local", runnerInstance: "r1", channelEpoch: "1", hostInstanceId: "h1", terminalEpoch: "t1" } },
    };
    const agentSession = (i) => ({
      sessionId: `session-${i}`,
      workspaceId: `workspace-${i}`,
      provider: { id: "claude" },
      liveness: { state: "alive", exactGeneration: true },
      clientProjection: { state: "absent", agents: [] },
      chatRuntime: null,
      runtime: { generation: { runnerPrincipal: "local", runnerInstance: "r1", channelEpoch: "1", hostInstanceId: `h-${i}`, terminalEpoch: `t-${i}` } },
    });

    const collectChat = vi.fn();
    const attached = await attachChatRuntimes([shell], { profile: { id: "local", transport: { kind: "local" } } }, { collect: collectChat });
    expect(attached).toEqual([shell]);
    expect(collectChat).not.toHaveBeenCalled();

    let inFlight = 0;
    let peak = 0;
    const readProjection = vi.fn(async (_backend, session) => {
      inFlight += 1;
      peak = Math.max(peak, inFlight);
      await new Promise((resolve) => setTimeout(resolve, 10));
      inFlight -= 1;
      return { state: "current", agents: [{ id: `agent-${session.sessionId}` }] };
    });
    const baseReport = {
      kind: "dure.sessions.list",
      source: { kind: "local_hmux" },
      sessions: [shell, ...Array.from({ length: 12 }, (_, i) => agentSession(i + 1))],
    };
    const wrapped = withBackendProjections(async () => baseReport, {
      localBackend: { profile: { id: "local", transport: { kind: "local" } } },
      readProjection,
    });
    const result = await wrapped({ action: "list" });
    expect(readProjection).toHaveBeenCalledTimes(12);
    expect(result.sessions[0].backendProjection).toBeNull();
    expect(peak).toBeLessThanOrEqual(6);
  });

  it("reuses the capabilities manifest across census pages and hostBuild without redundant spawns, and skips re-probing already-probed sessions", async () => {
    const calls = [];
    const page1 = [hmuxSession(1), hmuxSession(2)];
    const page2 = [hmuxSession(1), hmuxSession(2), hmuxSession(3)];
    const execute = vi.fn(async (argv) => {
      calls.push(argv);
      if (argv[1] === "capabilities") {
        return {
          kind: "success",
          stdout: JSON.stringify({
            schemaVersion: 2,
            buildInfo: { buildId: "0.2.136+current" },
            capabilities: [
              "bounded_session_catalog_query_v1",
              "bounded_session_catalog_pagination_v1",
            ],
          }),
        };
      }
      if (argv[2] === "session" && argv[3] === "list") {
        const query = JSON.parse(argv[argv.indexOf("--catalog-query-json") + 1]);
        const truncated = !query.page;
        return {
          kind: "success",
          stdout: JSON.stringify({
            schemaVersion: 1,
            complete: true,
            prioritizedItems: 0,
            sessions: truncated ? page1 : page2,
            truncation: { items: truncated, omittedCount: truncated ? 1 : 0 },
          }),
        };
      }
      if (argv[2] === "session" && argv[3] === "probe-batch") {
        const targets = JSON.parse(argv[argv.indexOf("--targets-json") + 1]);
        return {
          kind: "success",
          stdout: JSON.stringify({
            schemaVersion: 1,
            complete: true,
            results: targets.map((t) => ({
              sessionId: t.sessionId,
              workspaceId: t.workspaceId,
              liveness: "alive",
              status: "healthy",
              runnerPrincipal: "runner",
              runnerInstance: "runner-1",
              channelEpoch: "7",
              hostInstanceId: "host-1",
              terminalEpoch: "terminal-1",
            })),
          }),
        };
      }
      throw new Error(`unexpected argv: ${argv.join(" ")}`);
    });

    const collect = withInstalledHostBuild((query) =>
      collectLiveFirstSessionQuery(query, collectSessionQuery),
    );
    const report = await collect({ action: "list", hmuxCommand: "hmux-fake", execute });
    expect(report.kind).toBe("dure.sessions.list");
    expect(report.sessions.map((s) => s.sessionId)).toEqual(["session-1", "session-2", "session-3"]);
    expect(report.sessions[0].hostBuild?.installedId).toBe("0.2.136+current");
    const capabilityCalls = calls.filter((a) => a[1] === "capabilities");
    expect(capabilityCalls).toHaveLength(1);
    const probeBatches = calls
      .filter((a) => a[2] === "session" && a[3] === "probe-batch")
      .map((a) => JSON.parse(a[a.indexOf("--targets-json") + 1]).map((t) => t.sessionId));
    expect(probeBatches).toEqual([["session-1", "session-2"], ["session-3"]]);
  });
});
