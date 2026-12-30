import { describe, expect, it } from "vitest";
import { collectSessionQuery } from "../cli/lib/session-query.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";

const state = {
  terminal_epoch: "terminal-1", revision: "3", observed_through_output_seq: "11",
  lifecycle: "running", activity: "waiting", attention: "approval_required",
  attention_id: "attention-1", source: "provider_event", turn_completed_count: "2",
};

async function query(session, transport = "local") {
  const report = await collectSessionQuery({
    action: "show", sessionId: "session-1", workspaceId: "workspace-1",
    backend: { profile: { id: "qa", transport: { kind: transport }, expected: { capabilities: ["sessions.show"] } } },
    requestBackend: async () => ({
      backend: { id: "qa", generation: "qa-1", observedAtMs: Date.now() },
      result: { schemaVersion: 1, session },
    }),
  });
  expect(report.kind).toBe("dure.sessions.show");
  return report.session;
}

describe("Host runtime state in session inspection", () => {
  const boundary = { terminal_epoch: "terminal-1", observed_through_output_seq: "11", source: "process_inspection" };

  it.each(["local", "ssh"])("preserves Host execution and foreground identity through %s", async (transport) => {
    const session = await query(hmuxSession(1, {
      executionLocation: { ...boundary, location: { kind: "ssh", target: "qa@host.example" } },
      agentIdentity: { ...boundary, agent: "codex" },
    }), transport);
    expect(session.runtime.executionLocation).toEqual({
      terminalEpoch: "terminal-1", observedThroughOutputSeq: "11", source: "process_inspection",
      location: { kind: "ssh", target: "qa@host.example" },
    });
    expect(session.runtime.agentIdentity).toEqual({
      terminalEpoch: "terminal-1", observedThroughOutputSeq: "11", source: "process_inspection", agent: "codex",
    });
  });

  it("distinguishes positive local/shell observations from absent projections", async () => {
    const absent = await query(hmuxSession());
    expect(absent.runtime.executionLocation).toBeNull();
    expect(absent.runtime.agentIdentity).toBeNull();
    const shell = await query(hmuxSession(1, {
      executionLocation: { ...boundary, location: { kind: "local" } },
      agentIdentity: { ...boundary, agent: null },
    }));
    expect(shell.runtime.executionLocation.location).toEqual({ kind: "local" });
    expect(shell.runtime.agentIdentity.agent).toBeNull();
    expect(shell.runtime.agentIdentity).not.toBeNull();
  });

  it.each([
    { terminal_epoch: "retired" }, { observed_through_output_seq: "13" },
    { source: "terminal_inference" }, { source: "future_unsupported_source" },
  ])("keeps invalid execution and identity fences unavailable: %j", async (override) => {
    const session = await query(hmuxSession(1, {
      executionLocation: { ...boundary, location: { kind: "local" }, ...override },
      agentIdentity: { ...boundary, agent: "codex", ...override },
    }));
    expect(session.runtime.executionLocation).toBeNull();
    expect(session.runtime.agentIdentity).toBeNull();
  });

  it.each(["unprobed", "stale_transport", "generation_changed", "incompatible_protocol"])(
    "does not reuse identity or execution location on %s", async (health) => {
      const session = await query(hmuxSession(1, {
        health, executionLocation: { ...boundary, location: { kind: "local" } },
        agentIdentity: { ...boundary, agent: "codex" },
      }));
      expect(session.runtime.executionLocation).toBeNull();
      expect(session.runtime.agentIdentity).toBeNull();
    },
  );

  it.each([
    [{ kind: "ssh", target: "line\nbreak" }, "line\nbreak"],
    [{ kind: "ssh", target: "" }, ""],
    [{ kind: "invented" }, 4],
  ])("rejects malformed execution location and agent identity (%j)", async (location, agent) => {
    const session = await query(hmuxSession(1, {
      executionLocation: { ...boundary, location }, agentIdentity: { ...boundary, agent },
    }));
    expect(session.runtime.executionLocation).toBeNull();
    expect(session.runtime.agentIdentity).toBeNull();
  });

  it.each(["local", "ssh"])("preserves the fenced state through the %s backend", async (transport) => {
    const session = await query(hmuxSession(1, { agentRuntimeState: { ...state, unrelatedPayload: "must not project" } }), transport);
    expect(session.runtime.agentRuntimeState).toEqual({
      terminalEpoch: "terminal-1", revision: "3", observedThroughOutputSeq: "11",
      lifecycle: "running", activity: "waiting", attention: "approval_required",
      attentionId: "attention-1", source: "provider_event", turnCompletedCount: "2",
    });
  });

  it.each([undefined, null])("represents an absent projection as null (%s)", async (agentRuntimeState) => {
    expect((await query(hmuxSession(1, { agentRuntimeState }))).runtime.agentRuntimeState).toBeNull();
  });

  it.each([
    { terminal_epoch: "previous-terminal" }, { observed_through_output_seq: "13" },
    { revision: "-1" }, { revision: "03" }, { turn_completed_count: "NaN" },
    { lifecycle: "invented" }, { activity: "invented" }, { attention: "invented" },
    { attention_id: "x".repeat(513) }, { attention_id: "line\nbreak" },
    { source: "terminal_inference" }, { source: "unknown" },
  ])("does not certify an invalid or stale runtime fact: %j", async (override) => {
    const session = await query(hmuxSession(1, { agentRuntimeState: { ...state, ...override } }));
    expect(session.runtime.agentRuntimeState).toBeNull();
    expect(session.runtime.generation.terminalEpoch).toBe("terminal-1");
  });

  it.each(["unprobed", "stale_transport", "generation_changed", "incompatible_protocol"])(
    "does not reuse runtime state when the observation is %s", async (health) => {
      const session = await query(hmuxSession(1, { agentRuntimeState: state, health }));
      expect(session.runtime.agentRuntimeState).toBeNull();
      expect(session.liveness.exactGeneration).toBe(false);
    },
  );

  const failed = { ...state, attention: "error", attention_id: "attention-2" };

  it.each([
    ["usage_limit", "local"], ["rate_limit", "ssh"], ["provider_error", "local"],
  ])("says the failed turn stopped at %s through the %s backend", async (turnFailure, transport) => {
    const session = await query(hmuxSession(1, { agentRuntimeState: { ...failed, turn_failure: turnFailure } }), transport);
    expect(session.runtime.agentRuntimeState).toMatchObject({ attention: "error", turnFailure });
  });

  it.each([
    ["an older Host", failed],
    ["an unknown reason", { ...failed, turn_failure: "future_reason" }],
    ["a pending approval", { ...state, turn_failure: "usage_limit" }],
    ["a new turn", { ...failed, activity: "working", turn_failure: "usage_limit" }],
    ["an error without its episode", { ...failed, attention_id: null, turn_failure: "usage_limit" }],
  ])("reports no turn failure for %s", async (_, agentRuntimeState) => {
    const session = await query(hmuxSession(1, { agentRuntimeState }));
    expect(session.runtime.agentRuntimeState).not.toBeNull();
    expect(session.runtime.agentRuntimeState).not.toHaveProperty("turnFailure");
  });

  const quiet = { ...state, attention: "none", attention_id: null };

  it.each(["local", "ssh"])("says since when a quiet agent has been idle through the %s backend", async (transport) => {
    const session = await query(hmuxSession(1, { agentRuntimeState: quiet, semanticIdleMs: "90000" }), transport);
    expect(session.runtime.semanticIdleMs).toBe("90000");
    expect(session.idleSinceMs).toBe(session.liveness.observedAtMs - 90_000);
    expect(session.fieldSources.idleSinceMs).toBe("hmux_host");
  });

  it.each([
    ["an older Host", { agentRuntimeState: quiet }],
    ["a working agent", { agentRuntimeState: { ...quiet, activity: "working" }, semanticIdleMs: "1" }],
    ["background work", { agentRuntimeState: { ...quiet, background_work: true, activity: "working" }, semanticIdleMs: "1" }],
    ["a pending approval", { agentRuntimeState: state, semanticIdleMs: "1" }],
    ["a controller-reported state", { agentRuntimeState: { ...quiet, source: "controller_input" }, semanticIdleMs: "1" }],
    ["no runtime state", { semanticIdleMs: "1" }],
    ["a malformed age", { agentRuntimeState: quiet, semanticIdleMs: "01" }],
    ["a numeric age", { agentRuntimeState: quiet, semanticIdleMs: 1 }],
    ["an age older than the epoch", { agentRuntimeState: quiet, semanticIdleMs: "18446744073709551615" }],
    ["an exited generation", { agentRuntimeState: quiet, semanticIdleMs: "1", health: "exited" }],
    ["an unprobed generation", { agentRuntimeState: quiet, semanticIdleMs: "1", health: "unprobed" }],
  ])("reports no idle time for %s", async (_, overrides) => {
    const session = await query(hmuxSession(1, overrides));
    expect(session.runtime.semanticIdleMs).toBeNull();
    expect(session.idleSinceMs).toBeNull();
    expect(session.fieldSources.idleSinceMs).toBe("unavailable");
  });

  const load = { cpu_percent: 230, process_count: 12, window_ms: 3250 };

  it.each(["local", "ssh"])("reports the Host-measured load of the process tree through the %s backend", async (transport) => {
    const session = await query(hmuxSession(1, { processLoad: load }), transport);
    expect(session.processLoad).toEqual({ cpuPercent: 230, processCount: 12, windowMs: 3250 });
    expect(session.fieldSources.processLoad).toBe("hmux_host");
  });

  it.each([
    ["an older Host", {}],
    ["an unmeasured tree", { processLoad: null }],
    ["a tree without its provider", { processLoad: { ...load, process_count: 0 } }],
    ["an empty window", { processLoad: { ...load, window_ms: 0 } }],
    ["a negative share", { processLoad: { ...load, cpu_percent: -1 } }],
    ["a decimal-string share", { processLoad: { ...load, cpu_percent: "230" } }],
    ["a share past the wire width", { processLoad: { ...load, cpu_percent: 2 ** 32 } }],
    ["an exited generation", { processLoad: load, health: "exited" }],
    ["an unprobed generation", { processLoad: load, health: "unprobed" }],
  ])("reports no load for %s", async (_, overrides) => {
    const session = await query(hmuxSession(1, overrides));
    expect(session.processLoad).toBeNull();
    expect(session.fieldSources.processLoad).toBe("unavailable");
  });

  it("retains large decimal counters exactly and allows the captured output boundary", async () => {
    const counter = "18446744073709551615";
    const session = await query(hmuxSession(1, {
      output_seq: counter,
      agentRuntimeState: { ...state, revision: counter, turn_completed_count: counter, observed_through_output_seq: counter, attention: "none", attention_id: null },
    }));
    expect(session.runtime.agentRuntimeState).toMatchObject({
      revision: counter, turnCompletedCount: counter, observedThroughOutputSeq: counter, attentionId: null,
    });
  });

  it.each(["local", "ssh"])("projects a valid Host program status beside a running agent through %s", async (transport) => {
    const session = await query(hmuxSession(1, {
      agentRuntimeState: {
        ...state,
        program_status: {
          state: "blocked",
          blocked_kind: "question",
          app: "claude-code",
          message: "Which branch? 브랜치를 골라 주세요",
        },
      },
    }), transport);
    expect(session.runtime.agentRuntimeState.programStatus).toEqual({
      state: "blocked",
      blockedKind: "question",
      app: "claude-code",
      message: "Which branch? 브랜치를 골라 주세요",
    });

    const minimal = await query(hmuxSession(1, {
      agentRuntimeState: { ...state, program_status: { state: "done", app: "claude-code" } },
    }), transport);
    expect(minimal.runtime.agentRuntimeState.programStatus).toEqual({
      state: "done",
      app: "claude-code",
    });
  });

  it.each([
    ["null", null],
    ["a string", "working"],
    ["an unknown state", { state: "paused" }],
    ["blocked_kind outside blocked", { state: "working", blocked_kind: "question" }],
    ["an unknown blocked_kind", { state: "blocked", blocked_kind: "approval" }],
    ["an invalid app name", { state: "idle", app: "has space" }],
    ["an overlong app name", { state: "idle", app: "x".repeat(33) }],
    ["an empty message", { state: "idle", message: "" }],
    ["a multiline message", { state: "idle", message: "two\nlines" }],
    ["a C1 control character", { state: "idle", message: "c1\u0085" }],
    ["a bidi override", { state: "idle", message: "task\u202eok" }],
    ["invisible formatting", { state: "idle", message: "task\u200b" }],
    ["an overlong UTF-8 message", { state: "idle", message: "é".repeat(1025) }],
  ])("drops a malformed program status (%s) without dropping agentRuntimeState", async (_, program_status) => {
    const session = await query(hmuxSession(1, {
      agentRuntimeState: { ...state, program_status },
    }));
    expect(session.runtime.agentRuntimeState).not.toBeNull();
    expect(session.runtime.agentRuntimeState).not.toHaveProperty("programStatus");
  });

  it.each(["starting", "exited"])("omits program status for a %s agent", async (lifecycle) => {
    const session = await query(hmuxSession(1, {
      agentRuntimeState: {
        ...state,
        lifecycle,
        program_status: { state: "done", app: "claude-code" },
      },
    }));
    expect(session.runtime.agentRuntimeState).not.toBeNull();
    expect(session.runtime.agentRuntimeState).not.toHaveProperty("programStatus");
  });
});

it("keeps a resume choice distinct from an ordinary terminal dialog", async () => {
  const session = await query(hmuxSession(1, {
    agentRuntimeState: { ...state, attention: "input_required", input_reason: "resume_choice" },
  }));
  expect(session.runtime.agentRuntimeState.inputReason).toBe("resume_choice");
});
