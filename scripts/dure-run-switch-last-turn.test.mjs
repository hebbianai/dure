import { describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand } from "../cli/lib/runs-command.mjs";
import { runOf, runtimeOf, sendBackend, sessionRow, SHOW } from "./fixtures/send-backend.mjs";

// An account switch keeps the conversation, not the work its last turn failed
// on (#2676): the switch says so and names the command that continues it,
// unless the backend told the new session to continue (#2790).

const AGENTS = {
  chat: { agentId: "agent-chat", interactionProfile: "structured_protocol" },
  terminal: { agentId: "agent-terminal", interactionProfile: "native_cli", sessionId: "session-terminal" },
};
const WORK = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-1" };
const NOT_RESENT = "and the switch does not send its last turn again.";
const LIMIT = `This Agent stopped at its provider's limit, ${NOT_RESENT}`;
const TEXT = "You were stopped before you could go on; continue any work you have not finished.";
/** The command that continues `agentId`'s work, as a person runs it. */
const sendLine = (agentId, backendId = "local") => `dure send --backend ${backendId} ${agentId} '${TEXT}'`;
const continueLine = (agentId, backendId = "local") => `After the switch, continue it with: ${sendLine(agentId, backendId)}`;
/** Before a switch lands, only the backend knows whether it tells the new
 * session to continue. */
const unlessContinued = (agentId) => "This Agent stopped at its provider's limit.\n" +
  `If the switch does not tell its new session to continue, continue it with: ${sendLine(agentId)}`;
/** How a Terminal's Host reports a turn that failed for `reason`. */
const failedState = (reason) => ({ attention: "error", attention_id: "error-1", turn_failure: reason });

/** A backend with one Run, `worker`, in Chat or a terminal, whose last turn
 * failed for `failure` (null when it did not fail); a Terminal's Host reports
 * it as `hostState`. It runs on `account`, and each Apply is refused with the
 * next of `transitions`, then admitted with a receipt that also says `told`. */
function worker(mode, failure, { transitions = [], answers = {}, account = WORK, hostState = failedState, told = {} } = {}) {
  const { agentId, ...agent } = AGENTS[mode];
  const turn = { failure };
  const runtime = (selection = {}) => {
    const observed = runtimeOf(agentId, agent);
    Object.assign(observed.receipt, { providerConversationRef: "conversation-1", executionProfile: account, ...selection });
    return observed;
  };
  const f = sendBackend({
    agents: { [agentId]: agent },
    runs: [runOf({ agentId, name: "worker" })],
    answers: {
      "agent_runtime.projection.inspect": () => runtime(),
      "agent_conversation.read": () => ({ schemaVersion: 1, read: { type: "page", page: { rows: [], activeTurn: null,
        latestFailure: turn.failure && { itemId: "item-1", createdAtMs: 1, reason: turn.failure, userInput: "Ship it" },
        hasMore: false, finalCursor: { epoch: "timeline-1", sequence: 1 } } } }),
      [SHOW]: ({ body }) => ({ schemaVersion: 1, session: { ...sessionRow(body.sessionId, body.workspaceId),
        agentRuntimeState: { terminal_epoch: "terminal-1", revision: "2", observed_through_output_seq: "12",
          lifecycle: "running", activity: "waiting", attention: "none", attention_id: null,
          source: "provider_event", turn_completed_count: "0",
          ...(turn.failure ? hostState(turn.failure) : {}) } } }),
      "agent_runtime.transition": ({ body }) => transitions.shift() ?? { schemaVersion: 1,
        receipt: runtime({ selectionRevision: 2, executionProfile: body.targetExecutionProfile, ...told }).receipt },
      ...answers,
    },
  });
  // As a current backend: it keeps a change for its Agent's rest (#3902).
  f.backend.profile.expected = { ...f.backend.profile.expected,
    capabilities: [...(f.backend.profile.expected?.capabilities ?? []), "agent_runtime.transition.at_rest.v1"] };
  return { ...f, turn, switchAccount: (opts = {}, scope = {}) => collectRunsCommand({
    ...f, resolveBackend: async () => f.backend, environment: {}, errorOutput: () => {}, ...scope,
    opts: { rest: ["switch-account", "worker"], account: "default", ...opts },
  }) };
}

describe("an account switch after a failed turn", () => {
  it.each(Object.keys(AGENTS))("says that a %s agent's last turn is not sent again, and how to continue it", async (mode) => {
    const f = worker(mode, "rate_limit");
    const { agentId } = AGENTS[mode];
    const lastTurnFailure = { reason: "rate_limit", continueWith: ["send", "--backend", "local", agentId, TEXT] };
    const completed = `${LIMIT}\n${continueLine(agentId)}`;
    for (const [confirmRestart, state, lines] of [[false, "preview", unlessContinued(agentId)],
      [true, "completed", completed]]) {
      const report = await f.switchAccount({ confirmRestart });
      expect(report).toMatchObject({ ok: true, accountSwitch: { state, lastTurnFailure } });
      expect(formatRunsCommand(report)).toContain(lines);
    }
    // It only says so: the switch itself sends nothing.
    expect(f.writes()).toEqual([]);
  });

  it.each([
    ["usage_limit", "stopped at its provider's limit"],
    ["authentication_failed", "stopped at its sign-in"],
    ["context_window_exceeded", "ran out of context"],
    ["provider_error", "stopped on a provider error"],
    ["runtime_replaced", "was cut off when its session was replaced"],
    ["a_later_reason", "stopped on an error"],
  ])("names %s in words", async (reason, words) => {
    const text = formatRunsCommand(await worker("chat", reason).switchAccount({ confirmRestart: true }));
    expect(text).toContain(`This Agent ${words}, ${NOT_RESENT}`);
  });

  it("suggests no message for a turn that ran out of context, which fails the same way on any account", async () => {
    const report = await worker("chat", "context_window_exceeded").switchAccount({ confirmRestart: true });
    expect(report.accountSwitch.lastTurnFailure).toEqual({ reason: "context_window_exceeded" });
    expect(formatRunsCommand(report)).not.toContain("continue it with");
  });

  it.each([
    ["stopped at its sign-in", { attention: "input_required", attention_id: "gate-1", startup_gate: "login" },
      "authentication_failed", "stopped at its sign-in"],
    ["on an error without a reason", { attention: "error", attention_id: "error-1" }, null, "stopped on an error"],
  ])("reads a terminal agent's failure from a Host that shows it %s", async (_case, state, reason, words) => {
    const f = worker("terminal", "failed", { hostState: () => state });
    const report = await f.switchAccount({ confirmRestart: true });
    expect(report.accountSwitch.lastTurnFailure).toEqual({ reason,
      continueWith: ["send", "--backend", "local", "agent-terminal", TEXT] });
    expect(formatRunsCommand(report)).toContain(`This Agent ${words}, ${NOT_RESENT}`);
  });

  it("names the Agent by its ID, which no other Agent shares, when the app lists it under another name", async () => {
    const f = worker("chat", "usage_limit");
    const loadRegistry = () => ({ state: "available",
      agents: [{ id: "agent-chat", name: "login-fix", displayName: "Login fix", provider: "claude" }] });
    const text = formatRunsCommand(await f.switchAccount({ confirmRestart: true }, { loadRegistry }));
    expect(text).toContain("Login fix: account default (completed)");
    expect(text).toContain(continueLine("agent-chat"));
  });

  it("names the backend that switched the Agent, also when the environment chose it", async () => {
    const f = worker("chat", "usage_limit");
    const vm = { ...f.backend, profile: { ...f.backend.profile, id: "vm", transport: { kind: "ssh" } } };
    const text = formatRunsCommand(await f.switchAccount({ confirmRestart: true }, { resolveBackend: async () => vm }));
    expect(text).toContain(continueLine("agent-chat", "vm"));
  });

  it("offers the command for a new session the switch does not tell while it still waits for the old one", async () => {
    const f = worker("chat", "usage_limit", { transitions: [new BackendTransportError("backend_transport_remote_error", {
      details: { code: "agent_runtime_stop_outcome_unknown", disposition: "inspect" } })] });
    const report = await f.switchAccount({ confirmRestart: true });
    expect(report.accountSwitch.state).toBe("waiting");
    expect(formatRunsCommand(report)).toContain(unlessContinued("agent-chat"));
  });

  it.each(Object.keys(AGENTS))("says that the new session continues a %s agent's work when the backend told it to", async (mode) => {
    const { agentId } = AGENTS[mode];
    for (const read of ["rate_limit", null]) {
      const f = worker(mode, read, { told: { continuesTurnStoppedBy: "rate_limit" } });
      const report = await f.switchAccount({ confirmRestart: true });
      // The receipt says what the backend did, also when the failure could not be read.
      expect(report.accountSwitch).toMatchObject({ state: "completed", lastTurnFailure: { reason: "rate_limit",
        continued: true, continueWith: ["send", "--backend", "local", agentId, TEXT] } });
      // It says what the backend sent, not that the provider took it, so the command stays.
      expect(formatRunsCommand(report)).toContain(
        "This Agent stopped at its provider's limit, and the switch told its new session to continue its work.\n" +
        `If it does not go on, continue it with: ${sendLine(agentId)}`);
      expect(formatRunsCommand(report)).not.toContain(NOT_RESENT);
      // The switch itself sends nothing.
      expect(f.writes()).toEqual([]);
    }
  });

  it.each(Object.keys(AGENTS))("never waits long for a %s agent's failure, and Ctrl-C ends the read", async (mode) => {
    const f = worker(mode, "usage_limit");
    const interrupt = new AbortController();
    const reads = [];
    const requestBackend = async (profile, request, options) => {
      if (["agent_conversation.inspect", "agent_conversation.read", SHOW].includes(request.operation)) reads.push(options);
      return f.requestBackend(profile, request);
    };
    await f.switchAccount({ confirmRestart: true, whenIdle: true }, { requestBackend, signal: interrupt.signal });
    expect(reads.length).toBeGreaterThan(0);
    for (const options of reads) {
      expect(options.deadlineMs).toBeLessThanOrEqual(5_000);
      expect(options.signal).toBe(interrupt.signal);
    }
  });

  it.each(Object.keys(AGENTS))("says nothing when a %s agent's last turn did not fail", async (mode) => {
    const report = await worker(mode, null).switchAccount({ confirmRestart: true });
    expect(report.accountSwitch.state).toBe("completed");
    expect(report.accountSwitch).not.toHaveProperty("lastTurnFailure");
    expect(formatRunsCommand(report)).not.toContain(NOT_RESENT);
  });

  it.each([
    ["chat", "agent_conversation.read"], ["chat", "agent_conversation.inspect"], ["terminal", SHOW],
  ])("switches a %s agent all the same when %s does not answer", async (mode, operation) => {
    const f = worker(mode, "rate_limit", { answers: {
      [operation]: new BackendTransportError("backend_transport_timeout") } });
    const report = await f.switchAccount({ confirmRestart: true });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(report.accountSwitch).not.toHaveProperty("lastTurnFailure");
  });

  it("reports the turn that ended while --when-idle waited, not the one before it", async () => {
    const busy = () => new BackendTransportError("backend_transport_remote_error", { details: {
      code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_working" } });
    for (const [before, after] of [[null, "usage_limit"], ["usage_limit", null]]) {
      const f = worker("chat", before, { transitions: [busy()] });
      const report = await f.switchAccount({ confirmRestart: true, whenIdle: true },
        { pause: async () => { f.turn.failure = after; } });
      expect(report.accountSwitch).toMatchObject({ state: "completed", waited: { outcome: "answered", tries: 2 } });
      expect(report.accountSwitch.lastTurnFailure?.reason).toBe(after ?? undefined);
    }
  });

  it("reads a stopped Chat agent's failure from the conversation it kept", async () => {
    const closed = { schemaVersion: 1, state: "closed", agentId: "agent-chat", operationId: "close-1", stage: "stopped",
      source: { selectionRevision: 1, interactionProfile: "structured_protocol" },
      projectionContext: runtimeOf("agent-chat", AGENTS.chat).projectionContext };
    const f = worker("chat", "rate_limit", { answers: { "agent_runtime.projection.inspect": () => closed } });
    const report = await f.switchAccount();
    expect(report.accountSwitch).toMatchObject({ state: "preview", source: "stopped", lastTurnFailure: { reason: "rate_limit" } });
  });

  it("adds nothing to a switch that did not happen", async () => {
    const refused = (code, details) => [new BackendTransportError("backend_transport_remote_error", {
      details: { code, disposition: "retry_same", ...details } })];
    const busy = worker("chat", "rate_limit", { transitions: refused("agent_runtime_source_busy", { reasonCode: "agent_working" }) });
    const parked = worker("chat", "rate_limit", { transitions: refused("agent_runtime_repair_required") });
    const sameAccount = worker("chat", "rate_limit", { account: { kind: "provider_default" } });
    for (const [f, confirmRestart, state] of [[busy, true, "refused"], [parked, true, "exited"], [sameAccount, false, "unchanged"]]) {
      const report = await f.switchAccount({ confirmRestart });
      expect(report.accountSwitch.state).toBe(state);
      expect(formatRunsCommand(report)).not.toContain(NOT_RESENT);
    }
  });
});
