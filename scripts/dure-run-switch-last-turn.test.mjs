import { describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand } from "../cli/lib/runs-command.mjs";
import { runOf, runtimeOf, sendBackend, sessionRow, SHOW } from "./fixtures/send-backend.mjs";

// An account switch keeps the conversation, not the work its last turn failed
// on (#2676): the switch says so and names the command that continues it.

const AGENTS = {
  chat: { agentId: "agent-chat", interactionProfile: "structured_protocol" },
  terminal: { agentId: "agent-terminal", interactionProfile: "native_cli", sessionId: "session-terminal" },
};
const WORK = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-1" };
const LIMIT = "Its last turn stopped at its provider's limit, and the switch does not send it again.";
const CONTINUE = "Continue it on the new account: dure send worker " +
  "'Your last turn failed before it finished; continue where you left off.'";

/** A backend with one Run, `worker`, in Chat or a terminal, whose last turn
 * failed for `failure` (null when it did not fail). It runs on `account`, and
 * each Apply is refused with the next of `transitions`, then admitted. */
function worker(mode, failure, { transitions = [], answers = {}, account = WORK } = {}) {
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
          lifecycle: "running", activity: "waiting", attention: turn.failure ? "error" : "none",
          attention_id: turn.failure ? "error-1" : null, source: "provider_event", turn_completed_count: "0",
          ...(turn.failure ? { turn_failure: turn.failure } : {}) } } }),
      "agent_runtime.transition": ({ body }) => transitions.shift() ?? { schemaVersion: 1,
        receipt: runtime({ selectionRevision: 2, executionProfile: body.targetExecutionProfile }).receipt },
      ...answers,
    },
  });
  return { ...f, turn, switchAccount: (opts = {}, scope = {}) => collectRunsCommand({
    ...f, resolveBackend: async () => f.backend, environment: {}, errorOutput: () => {}, ...scope,
    opts: { rest: ["switch-account", "worker"], account: "default", ...opts },
  }) };
}

describe("an account switch after a failed turn", () => {
  it.each(Object.keys(AGENTS))("says that a %s agent's last turn is not sent again, and how to continue it", async (mode) => {
    const f = worker(mode, "rate_limit");
    const preview = await f.switchAccount();
    expect(preview).toMatchObject({ ok: true, accountSwitch: { state: "preview", lastTurnFailure: { reason: "rate_limit" } } });
    expect(formatRunsCommand(preview)).toContain(`${LIMIT}\n${CONTINUE}`);

    const applied = await f.switchAccount({ confirmRestart: true });
    expect(applied).toMatchObject({ ok: true, accountSwitch: { state: "completed", lastTurnFailure: { reason: "rate_limit" } } });
    expect(formatRunsCommand(applied)).toContain(`${LIMIT}\n${CONTINUE}`);
    // It only says so: the switch itself sends nothing.
    expect(f.writes()).toEqual([]);
  });

  it.each([
    ["usage_limit", "stopped at its provider's limit"],
    ["authentication_failed", "failed at sign-in"],
    ["context_window_exceeded", "ran out of context"],
    ["provider_error", "failed on a provider error"],
    ["runtime_replaced", "was cut off when its session was replaced"],
    ["a_later_reason", "failed"],
  ])("names %s in words", async (reason, words) => {
    const text = formatRunsCommand(await worker("chat", reason).switchAccount({ confirmRestart: true }));
    expect(text).toContain(`Its last turn ${words}, and the switch does not send it again.`);
  });

  it("names the backend the person chose in the command that continues the work", async () => {
    const f = worker("chat", "usage_limit");
    const text = formatRunsCommand(await f.switchAccount({ confirmRestart: true, backendSpecified: true, backend: "vm" }));
    expect(text).toContain("dure send --backend vm worker 'Your last turn failed");
  });

  it.each(Object.keys(AGENTS))("says nothing when a %s agent's last turn did not fail", async (mode) => {
    const report = await worker(mode, null).switchAccount({ confirmRestart: true });
    expect(report.accountSwitch.state).toBe("completed");
    expect(report.accountSwitch).not.toHaveProperty("lastTurnFailure");
    expect(formatRunsCommand(report)).not.toContain("Its last turn");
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
      expect(report.accountSwitch.lastTurnFailure).toEqual(after ? { reason: after } : undefined);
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
      expect(formatRunsCommand(report)).not.toContain("Its last turn");
    }
  });
});
