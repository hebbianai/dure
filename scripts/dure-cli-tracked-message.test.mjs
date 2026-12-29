import { afterEach, expect, test, vi } from "vitest";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { sendTrackedMessage, readMessageTracking, queryTrackedMessage } from "../cli/lib/tracked-message.mjs";
import { collectWait, parseWaitArguments, runWaitCommand } from "../cli/lib/wait-command.mjs";
import { formatDelivery } from "../cli/lib/send-command.mjs";
import { deferredWake, formatLimitMenuWait, inboxReadWakeNotice } from "../cli/lib/deferred-wake.mjs";
import { sessionLimitResetMs } from "../cli/lib/recovery-waits.mjs";
import { BACKEND_TRANSPORT_API_VERSION, BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { parseBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { runAnswer } from "../cli/lib/run-answer.mjs";
import { succeededNativeReceipt, succeededStructuredReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { ORCHESTRATION_API_VERSION } from "../cli/lib/contracts/orchestration-envelope.mjs";
const roots = [];
afterEach(() => { for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true }); });
const generation = { runnerPrincipal: "owner", runnerInstance: "runner", channelEpoch: "1", hostInstanceId: "host", terminalEpoch: "epoch" };
const backend = { profile: { id: "local" } };
const live = { session: { sessionId: "session", workspaceId: "workspace", provider: { id: "codex" }, liveness: { exactGeneration: true }, runtime: { sessionClass: "managed", generation } } };
const context = { target: { authority: { workspaceId: "workspace" } }, coordinatorGrant: { participant: "author" }, interactionCapability: "secret-capability", endpointFence: { endpointRef: "endpoint" } };
function fixture() { const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-message-test-")); roots.push(root); return { environment: { DURE_HOME: root }, backend, querySession: vi.fn(async () => live) }; }

test("tracked send retains private read authority before an uncertain mutation and never retries", async () => {
  const options = fixture(); let receiptPath;
  const request = vi.fn(async (_, method) => { if (method.startsWith("dispatch.context")) return context; throw new Error("connection lost"); });
  try { await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "private message", { ...options, request }); } catch (error) { expect(error.code).toBe("message_submission_unknown"); expect(error.message).toContain("so do not resend. Read its state now with dure wait --message"); expect(error.message).toContain("--timeout 0 --json"); receiptPath = error.receiptPath; }
  // One open, then one exact read of the query it kept; never a second open.
  expect(request.mock.calls.map(([, method]) => method)).toEqual(["dispatch.context.get.exact-session", "interaction.message.open.exact-session", "interaction.progress"]);
  const saved = readMessageTracking(receiptPath);
  expect(saved.query.readCapability).toBe("secret-capability");
  expect(fs.readFileSync(receiptPath, "utf8")).not.toContain("private message");
  expect(fs.statSync(receiptPath).mode & 0o077).toBe(0);
});

/** A local backend profile whose requests a fake exchange answers, recording
 * the deadline the CLI gave each orchestration method. */
function recordingBackend(receipts) {
  const deadlines = [];
  const profile = parseBackendProfiles(JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles: [{
    id: "local", default: true, transport: { kind: "local", endpoint: { kind: "unix_socket", path: "/fixture/backend.sock" } },
    auth: { kind: "peer" }, trust: { kind: "local_peer" },
    expected: { backendId: "local-backend", generation: "generation-1", protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
      capabilities: ["orchestration.invoke", "orchestration.interaction.progress_v1"] },
    deadlineMs: 185_000,
  }] })).profiles[0];
  const localExchange = async (_endpoint, bytes, { deadlineMs }) => {
    const request = JSON.parse(Buffer.from(bytes).toString("utf8"));
    const { method, body } = request.body;
    deadlines.push([method, deadlineMs]);
    return { kind: "success", stdout: Buffer.from(`${JSON.stringify({ schemaVersion: 1, apiVersion: BACKEND_TRANSPORT_API_VERSION,
      kind: "dure.backend.response", requestId: request.requestId,
      backend: { id: "local-backend", generation: "generation-1", protocol: { major: 1, minor: 0 },
        capabilities: profile.expected.capabilities, observedAtMs: Date.now() },
      result: { apiVersion: ORCHESTRATION_API_VERSION, method, receipt: receipts[method](body) } })}\n`) };
  };
  return { backend: { profile, transportOptions: { localExchange } }, deadlines };
}

// The backend answers a message open only after it has stored the message and
// written its wake to the target's terminal, which can take several seconds
// (#1219). A shorter deadline turned a stored message into an unknown outcome.
test("a tracked send gives the backend its profile's deadline, and a wait read its own", async () => {
  const { backend: recording, deadlines } = recordingBackend({
    "dispatch.context.get.exact-session": () => context,
    "interaction.message.open.exact-session": () => ({ deliveries: [{ receiptId: "delivery", wake: { state: "triggered" } }] }),
    "interaction.progress": (body) => ({ interactionId: body.interactionId, deliveries: [] }),
  });
  const options = { ...fixture(), backend: recording };
  const sent = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", options);
  expect(sent.receipt).toMatchObject({ delivery: "accepted" });
  expect(deadlines).toEqual([["dispatch.context.get.exact-session", 185_000], ["interaction.message.open.exact-session", 185_000]]);
  const tracking = readMessageTracking(sent.receipt.receiptPath);
  await queryTrackedMessage({ tracking, backend: recording, deadlineMs: 2500, querySession: options.querySession });
  expect(deadlines.at(-1)).toEqual(["interaction.progress", 2500]);
});

test("tracked send refuses a backend that cannot be used before looking up the Session", async () => {
  const options = fixture();
  const request = vi.fn();
  const error = new BackendTransportError("backend_transport_capability_missing", { details: { capability: "phone_hub.v1" } });
  await expect(sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello",
    { ...options, backend: { error }, request })).rejects.toMatchObject({
    code: "dure_send_backend_unavailable", cause: error,
    message: "The backend cannot be used (backend_transport_capability_missing): the backend does not provide a " +
      "required capability (phone_hub.v1). Nothing was sent.",
  });
  expect(options.querySession).not.toHaveBeenCalled();
  expect(request).not.toHaveBeenCalled();
});

test("tracked send carries the observed background work only to the sender", async () => {
  const options = fixture();
  options.querySession.mockResolvedValueOnce({ session: {
    ...live.session, liveness: { exactGeneration: true, state: "alive" },
    runtime: { ...live.session.runtime, agentRuntimeState: { activity: "working", attention: "none", backgroundWork: true } },
  } });
  const result = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello",
    { ...options, request: async (_, method) => method.startsWith("dispatch.context") ? context : { deliveries: [] } });
  expect(options.querySession).toHaveBeenCalledTimes(1);
  expect(result.backgroundWork).toBe(true);
  expect(result.receipt).not.toHaveProperty("backgroundWork");
});

test("tracked send exposes only the message handle, without read capabilities", async () => {
  const result = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...fixture(), request: async (_, method) => method.startsWith("dispatch.context") ? context : { deliveries: [] } });
  expect(result.receipt.kind).toBe("durable_message");
  expect(JSON.stringify(result)).not.toContain("secret-capability");
  expect(readMessageTracking(result.receipt.receiptPath).query.interactionId).toBe(result.receipt.interactionId);
});

test("only the exact receipt and Host generation associate a wake turn", async () => {
  const tracking = { session: { ...generation, sessionId: "session", workspaceId: "workspace" }, backendId: "local", query: { interactionId: "message" } };
  const receipt = { interactionId: "message", deliveries: [{ delivery: { receiptId: "delivery" }, observedAtMs: null, acknowledgedAtMs: null }] };
  const runtime = { ...live.session.runtime, agentRuntimeState: { progress: { report: { message_turns: [{ delivery_receipt_id: "delivery", turn_id: "turn" }] } } } };
  const querySession = async () => ({ session: { ...live.session, runtime } });
  const options = { tracking, backend, request: async () => receipt, querySession };
  expect((await queryTrackedMessage(options)).receipt).toMatchObject({ observed: false, acknowledged: false, wakeTurnStarted: true });
  runtime.generation = { ...generation, terminalEpoch: "replacement" };
  expect((await queryTrackedMessage(options)).receipt).toMatchObject({ wakeTurnStarted: false, runtimeObservation: "generation_changed" });
  receipt.deliveries[0].observedAtMs = 123;
  expect((await queryTrackedMessage(options)).receipt.observed).toBe(true);
});

test("a wake turn that names the short receipt reference belongs to that delivery", async () => {
  const receiptId = "delivery-b9d71327b933c911e868b53b44d0cbee1c1c5d42d6bb4e2a541efd1f3ede9044";
  const tracking = { session: { ...generation, sessionId: "session", workspaceId: "workspace" }, backendId: "local", query: { interactionId: "message" } };
  const receipt = { interactionId: "message", deliveries: [{ delivery: { receiptId }, observedAtMs: null, acknowledgedAtMs: null }] };
  const turns = [{ delivery_receipt_id: "b9d71327b934", turn_id: "other" }];
  const runtime = { ...live.session.runtime, agentRuntimeState: { progress: { report: { message_turns: turns } } } };
  const options = { tracking, backend, request: async () => receipt, querySession: async () => ({ session: { ...live.session, runtime } }) };
  expect((await queryTrackedMessage(options)).receipt.wakeTurnStarted).toBe(false);
  turns.push({ delivery_receipt_id: "b9d71327b933", turn_id: "turn" });
  expect((await queryTrackedMessage(options)).receipt.wakeTurns).toEqual([{ delivery_receipt_id: "b9d71327b933", turn_id: "turn" }]);
});

test("a digest wake's turn starts the turn of every message it covered", async () => {
  const covered = "delivery-5e1d2c3b4a59e5d4c3b2a1f0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a3f2e1d0";
  const named = "delivery-0123456789abcdef0123456789abcdef0123456789abcdef0123456789ab";
  const tracking = { session: { ...generation, sessionId: "session", workspaceId: "workspace" }, backendId: "local", query: { interactionId: "message" } };
  const receipt = { interactionId: "message", deliveries: [{ delivery: { receiptId: covered }, observedAtMs: null, acknowledgedAtMs: null }] };
  const turns = [{ delivery_receipt_id: "0123456789ab", turn_id: "digest-turn" }];
  const runtime = { ...live.session.runtime, agentRuntimeState: { progress: { report: { message_turns: turns } } } };
  const options = { tracking, backend, request: async () => receipt, querySession: async () => ({ session: { ...live.session, runtime } }) };
  expect((await queryTrackedMessage(options)).receipt.wakeTurnStarted).toBe(false);
  receipt.deliveries[0].wakeNamedReceiptId = named;
  expect((await queryTrackedMessage(options)).receipt).toMatchObject({ wakeTurnStarted: true, wakeTurns: turns });
});

test("message waits select one condition, time out without replay and never count an unrelated response", async () => {
  const options = parseWaitArguments(["--message", "/private/receipt.json", "--until", "observed", "--timeout", "1"]);
  let time = 0;
  const result = await collectWait(options, { backend, tracking: { query: { interactionId: "message" } }, now: () => time, pause: async ms => { time += ms; }, queryMessage: async () => ({ receipt: { observed: false, wakeTurnStarted: true } }) });
  expect(result.exitCode).toBe(124);
  expect(() => parseWaitArguments(["--message", "receipt", "--task", "task"])).toThrow();
});

// A sender that must report whether its message landed reads the receipt
// once instead of waiting for the inbox read (#1219).
test("a message wait with --timeout 0 reads the receipt once and reports it without waiting", async () => {
  const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "0"]);
  expect(options.timeoutMs).toBe(0);
  const deliveries = [{ wake: { state: "queued_until_next_turn", reasonCode: "hmux_input_draft_pending" } }];
  const pending = { receipt: { acceptedAtMs: 1, observed: false, wakeTurnStarted: false, deliveries, pendingDeliveryCount: 1 } };
  let time = 0;
  const queryMessage = vi.fn(async ({ deadlineMs }) => { time += 40; return deadlineMs === 2500 ? pending : {}; });
  const wait = (adapters) => collectWait(options, { backend, tracking: { query: { interactionId: "message" } },
    now: () => time, pause: async (ms) => { time += ms; }, queryMessage, ...adapters });
  const result = await wait();
  // One read with the whole request deadline, never one cut to the zero timeout.
  expect(queryMessage).toHaveBeenCalledTimes(1);
  expect(result).toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" }, observation: pending.receipt,
    diagnostic: { wakeReasonCode: "hmux_input_draft_pending" } });
  expect(await wait({ queryMessage: async () => ({ receipt: { ...pending.receipt, observed: true } }) })).toMatchObject({ state: "completed", exitCode: 0 });
  const unstored = Object.assign(new Error("not stored"), { code: "message_not_stored" });
  expect(await wait({ queryMessage: async () => { throw unstored; } })).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_message_not_stored" } });
  const unanswered = vi.fn(async () => { throw new BackendTransportError("backend_transport_timeout"); });
  expect(await wait({ queryMessage: unanswered })).toMatchObject({ state: "unknown", exitCode: 124,
    error: { code: "wait_timeout", cause: { code: "backend_transport_timeout" } } });
  expect(unanswered).toHaveBeenCalledTimes(1);
  for (const timeout of ["", " ", "-1", "nope"]) {
    expect(() => parseWaitArguments(["--message", "/private/receipt.json", "--timeout", timeout])).toThrow();
  }
});

test("an exited Session is refused before any backend request", async () => {
  const options = fixture();
  options.querySession = vi.fn(async () => ({ session: { ...live.session, liveness: { state: "exited", exactGeneration: true } } }));
  const request = vi.fn();
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error).toMatchObject({ code: "dure_send_session_exited", sessionId: "session" });
  expect(error.message).toContain("Nothing was sent");
  expect(request).not.toHaveBeenCalled();
  expect(fs.existsSync(path.join(options.environment.DURE_HOME, "message-receipts"))).toBe(false);
});

test("a context lookup failure reports typed codes as unsent, without backend text", async () => {
  const options = fixture();
  const request = vi.fn(async () => { throw new BackendTransportError("backend_transport_remote_error", { details: { code: "orchestration_session_unavailable", reasonCode: "hmux_descriptor_unavailable", disposition: "retry_same" } }); });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.code).toBe("dure_send_context_unavailable");
  expect(error.deliveryState).toBe("not_sent");
  expect(error.message).toContain("orchestration_session_unavailable: hmux_descriptor_unavailable");
  expect(error.message).toContain("Nothing was sent");
  expect(request).toHaveBeenCalledTimes(1);
});

function noInbox() {
  throw new BackendTransportError("backend_transport_remote_error", {
    details: { code: "orchestration_generation_conflict", reasonCode: "session_dispatch_unassigned", disposition: "terminal" },
  });
}

const ssh = { profile: { id: "remote-a", transport: { kind: "ssh" },
  expected: { capabilities: ["orchestration.invoke", "orchestration.interaction.progress_v1"] } } };

test("a remote launch checks the actual terminal inbox once and reports a missing one without failing the Run", async () => {
  const receipt = succeededNativeReceipt({ sessionId: "session-replaced", launchIdempotencyKey: "restart-1" });
  const session = receipt.completed.find(({ stage }) => stage === "runtime_launch").evidence.session;
  const requestContext = vi.fn(noInbox);
  const report = { kind: "dure.agent_spawn.apply", found: true, receipt };
  const options = { backend: ssh, requestContext };
  const answer = JSON.parse(await runAnswer(report, { ...options, json: true }));
  expect(requestContext).toHaveBeenCalledExactlyOnceWith(ssh, "dispatch.context.get.exact-session",
    { schemaVersion: 1, session }, { deadlineMs: 2500 });
  expect(answer.summary.state).toBe("succeeded");
  expect(answer.hostWarnings[0].message).toContain("dure integration status --global --provider codex --remote --backend remote-a");
  expect(await runAnswer(report, options)).toContain(answer.hostWarnings[0].message);
});

test("no missing inbox warning for local, Chat, older backends, an open inbox or an inconclusive read", async () => {
  const requestContext = vi.fn().mockResolvedValueOnce(context).mockRejectedValueOnce(new Error("private"));
  const report = { kind: "dure.agent_spawn.apply", found: true, receipt: succeededNativeReceipt() };
  for (const [selected, receipt] of [[backend, report.receipt], [ssh, succeededStructuredReceipt()],
    [{ profile: { ...ssh.profile, expected: { capabilities: [] } } }, report.receipt], [ssh, report.receipt], [ssh, report.receipt]]) {
    const answer = await runAnswer({ ...report, receipt }, { backend: selected, requestContext, json: true });
    expect(answer).not.toMatch(/hostWarnings|secret-capability|private/);
  }
  expect(requestContext).toHaveBeenCalledTimes(2);
});

test("a remote send without an inbox shows the server check and conditional setup, never a local fallback", async () => {
  const options = fixture();
  const request = vi.fn(noInbox);
  const error = await sendTrackedMessage({}, "hello", { ...options, backend: ssh, request }).catch((caught) => caught);
  expect(error.deliveryState).toBe("not_sent");
  expect(error.message).toContain("dure integration status --global --provider codex --remote --backend remote-a");
  expect(error.message).toContain("dure integration install --global --provider codex --approve-global-config --remote --backend remote-a");
  expect(error.message).not.toContain("without --track");
  expect(request).toHaveBeenCalledTimes(1);
});

test("a destination without an inbox names its Session and how to reach it", async () => {
  const options = fixture();
  const request = vi.fn(noInbox);
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.code).toBe("dure_send_context_unavailable");
  expect(error.deliveryState).toBe("not_sent");
  expect(error.message).toMatch(/^The message context of Session session is unavailable \(orchestration_generation_conflict: session_dispatch_unassigned\)\. Nothing was sent\. /);
  expect(error.message).toContain("no Dispatch binds its current generation");
  expect(error.message).toContain("without --track");
  expect(error.message).not.toContain("dure ls --alive");
  expect(request).toHaveBeenCalledTimes(1);
  expect(fs.existsSync(path.join(options.environment.DURE_HOME, "message-receipts"))).toBe(false);
});

test("an older backend's bare generation conflict still names the destination Session", async () => {
  const options = fixture();
  const request = vi.fn(async () => { throw new BackendTransportError("backend_transport_remote_error", { details: { code: "orchestration_generation_conflict", disposition: "terminal" } }); });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.message).toBe("The message context of Session session is unavailable (orchestration_generation_conflict). Nothing was sent; check the target with dure ls --alive.");
});

test("a deferred wake explains why no prompt was written, without implying a resend", () => {
  const queued = (reasonCode) => [{ wake: { state: "queued_until_next_turn", reasonCode } }];
  expect(deferredWake(queued("hmux_input_draft_pending"))).toMatchObject({ reason: "wake_deferred", wakeReasonCode: "hmux_input_draft_pending", message: expect.stringContaining("unsubmitted input at its prompt") });
  expect(deferredWake(queued("hmux_agent_prompt_runtime_changed")).message).toContain("prompt was not taking input");
  expect(deferredWake(queued("hmux_agent_prompt_runtime_changed")).message).toContain("at its next step");
  expect(deferredWake(queued("hmux_agent_prompt_runtime_changed")).message).toContain("retries the wake");
  expect(deferredWake(queued("provider_wake_signed_out"))).toMatchObject({ wakeReasonCode: "provider_wake_signed_out", message: expect.stringContaining("signed out") });
  expect(deferredWake(queued("provider_wake_signed_out")).message).toContain("signs in again or account recovery moves it");
  expect(deferredWake(queued("hmux_agent_prompt_runtime_changed")).message).toContain("has not shown since it started that its prompt is ready");
  // A backend of 0.3.68 or older holds a restarted agy's messages until its first turn.
  expect(deferredWake(queued("provider_wake_awaits_first_turn"))).toMatchObject({ wakeReasonCode: "provider_wake_awaits_first_turn", message: expect.stringContaining("waits for the agent's next turn") });
  expect(deferredWake(queued("provider_wake_awaits_first_turn")).message).toContain("nothing is typed");
  expect(deferredWake(queued("provider_wake_awaits_first_turn")).message).toContain("for up to 24 hours");
  expect(deferredWake(queued("hmux_input_held_at_limit"))).toMatchObject({ wakeReasonCode: "hmux_input_held_at_limit", message: expect.stringContaining("has not reset") });
  expect(deferredWake(queued("hmux_input_held_at_limit")).message).toContain("once the limit resets");
  expect(deferredWake(queued("hmux_input_held_at_limit")).message).toContain("for up to 24 hours after that");
  expect(deferredWake(queued("superseded_by_repeat"))).toMatchObject({ wakeReasonCode: "superseded_by_repeat", message: expect.stringContaining("The newer copy carries the wake") });
  expect(deferredWake(queued("superseded_by_replacement"))).toMatchObject({ wakeReasonCode: "superseded_by_replacement", message: expect.stringContaining("same --replaces key") });
  expect(deferredWake(queued("earlier_wake_unread"))).toMatchObject({ wakeReasonCode: "earlier_wake_unread", message: expect.stringContaining("returns this message too") });
  expect(deferredWake(queued("earlier_wake_unread")).message).toContain("only if that read leaves this message unread");
  expect(deferredWake(queued("constructor")).message).toContain("prompt was not taking input");
  expect(deferredWake(queued("hmux_agent_prompt_runtime_changed")).message).toContain("or what a person's Enter opened there (such as a /model list)");
  expect(deferredWake([{ wake: { state: "triggered", effectRef: "effect" } }])).toBeNull();
  expect(deferredWake(undefined)).toBeNull();
});

test("an Antigravity limit-menu wake names the menu and its reset clock, without calling readWaits for other wakes (#5049)", async () => {
  const sameDayNow = new Date(2026, 6, 15, 20, 0).getTime();
  const resetAt938 = new Date(2026, 6, 15, 21, 38).getTime();
  expect(formatLimitMenuWait(resetAt938, sameDayNow)).toBe(
    "Waits until Antigravity's limit menu is closed (the limit resets at 9:38 PM)",
  );
  expect(formatLimitMenuWait(null, sameDayNow)).toBe(
    "Waits until Antigravity's limit menu is closed",
  );
  expect(formatLimitMenuWait(sameDayNow - 1_000, sameDayNow)).toBe(
    "Waits until Antigravity's limit menu is closed",
  );

  const queued = [{ wake: { state: "queued_until_next_turn", reasonCode: "hmux_input_limit_menu" } }];
  expect(deferredWake(queued, { limitResetsAtMs: resetAt938, nowMs: sameDayNow })).toEqual({
    reason: "wake_deferred",
    wakeReasonCode: "hmux_input_limit_menu",
    limitResetsAtMs: resetAt938,
    message: "Waits until Antigravity's limit menu is closed (the limit resets at 9:38 PM)",
  });

  // Tracked send reads recovery waits only when a wake is held behind the limit menu.
  const futureReset = Date.now() + 60 * 60_000;
  const agyLive = {
    session: {
      ...live.session,
      provider: { id: "antigravity" },
      runtime: {
        ...live.session.runtime,
        agentRuntimeState: { terminalEpoch: "epoch", limitMenuSinceMs: Date.now() - 10_000 },
      },
    },
  };
  const readWaits = vi.fn(async () => ({
    waits: [],
    limits: [],
    waitedLimits: [],
    limitMenus: [{ terminalEpoch: "epoch", sinceUnixMs: agyLive.session.runtime.agentRuntimeState.limitMenuSinceMs, resetsAtMs: futureReset }],
  }));
  const options = { ...fixture(), querySession: vi.fn(async () => agyLive), readWaits };
  const sent = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", {
    ...options,
    request: async (_, method) => method.startsWith("dispatch.context") ? context : { deliveries: queued },
  });
  expect(readWaits).toHaveBeenCalledTimes(1);
  expect(sent.limitResetsAtMs).toBe(futureReset);
  const agent = { id: "agent-1", name: "worker" };
  const text = formatDelivery(agent, sent, { json: false });
  expect(text).toContain("Waits until Antigravity's limit menu is closed (the limit resets at ");
  const report = JSON.parse(formatDelivery(agent, sent, { json: true }));
  expect(report.diagnostic).toMatchObject({
    reason: "wake_deferred",
    wakeReasonCode: "hmux_input_limit_menu",
    limitResetsAtMs: futureReset,
    message: expect.stringContaining("Waits until Antigravity's limit menu is closed (the limit resets at "),
  });

  // `dure wait --message --timeout 0` surfaces the same line and reset time.
  const tracking = readMessageTracking(sent.receipt.receiptPath);
  const progress = {
    interactionId: tracking.query.interactionId,
    acceptedAtMs: 1,
    deliveries: [{ delivery: { receiptId: "delivery-1", wake: queued[0].wake }, queuedAtMs: 1, observedAtMs: null, acknowledgedAtMs: null }],
  };
  const waited = await collectWait(parseWaitArguments(["--message", sent.receipt.receiptPath, "--timeout", "0"]), {
    backend,
    tracking,
    queryMessage: (args) => queryTrackedMessage({
      ...args,
      request: async () => progress,
      querySession: async () => agyLive,
      readWaits,
    }),
  });
  expect(waited).toMatchObject({
    exitCode: 124,
    diagnostic: {
      wakeReasonCode: "hmux_input_limit_menu",
      limitResetsAtMs: futureReset,
      message: expect.stringContaining("Waits until Antigravity's limit menu is closed (the limit resets at "),
    },
  });

  // A normal wake does not issue a recovery-waits call.
  const unusedReadWaits = vi.fn();
  await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", {
    ...fixture(),
    readWaits: unusedReadWaits,
    request: async (_, method) => method.startsWith("dispatch.context")
      ? context
      : { deliveries: [{ wake: { state: "triggered", effectRef: "effect" } }] },
  });
  expect(unusedReadWaits).not.toHaveBeenCalled();

  // `sessionLimitResetMs` ignores null sessions, mismatched menu instances, and passing-fault waits.
  expect(sessionLimitResetMs(null, { limitMenus: [] })).toBeNull();
  expect(sessionLimitResetMs(agyLive.session, {
    waits: [{ agentId: "agent-1", attemptId: "att-1", resumeAtMs: futureReset }],
    limits: [],
    waitedLimits: [],
    limitMenus: [{ terminalEpoch: "epoch", sinceUnixMs: 12345, resetsAtMs: futureReset }],
  })).toBeNull();
});

test("a Session reading its own inbox learns why its messages have no wake line yet and what ends the wait", () => {
  const queued = (reasonCode) => ({ wake: { state: "queued_until_next_turn", reasonCode } });
  const busy = queued("hmux_agent_prompt_runtime_changed");
  const one = inboxReadWakeNotice([busy, { wake: { state: "triggered", effectRef: "effect" } }]);
  expect(one).toMatch(/^1 of these messages has no wake line yet/);
  expect(one).toContain("prompt was not taking input");
  expect(one).toContain("what a person's Enter opened (such as a /model list)");
  expect(one).toContain("a running turn holds it on a provider that takes no input during a turn; hmux_agent_prompt_runtime_changed can mean any of these but the unsent text");
  expect(one).toContain("at the next step on a provider that takes input during a turn, such as Claude Code");
  expect(one).toContain("A message you acknowledge gets no wake line");
  expect(one).toContain("limit: 1");
  expect(inboxReadWakeNotice([busy, queued("hmux_input_draft_pending")])).toMatch(/^2 of these messages have /);
  for (const carried of ["earlier_wake_unread", "superseded_by_repeat", "superseded_by_replacement"]) {
    expect(inboxReadWakeNotice([queued(carried)]), carried).toBeUndefined();
  }
  expect(inboxReadWakeNotice([busy, queued("earlier_wake_unread")])).toMatch(/^1 of these messages has /);
  expect(inboxReadWakeNotice([{ wake: { state: "triggered", effectRef: "effect" } }, { state: "observed" }])).toBeUndefined();
  expect(inboxReadWakeNotice([])).toBeUndefined();
  expect(inboxReadWakeNotice(undefined)).toBeUndefined();
});

test("a message wait reports a signed-out wake from interaction progress until the inbox reads it", async () => {
  const wake = { state: "queued_until_next_turn", reasonCode: "provider_wake_signed_out", updatedAtMs: 2 };
  const delivery = { receiptId: "delivery-abc", eventCursor: 1, participant: "worker", state: "queued", wake };
  const progress = { delivery, queuedAtMs: 1, observedAtMs: null, acknowledgedAtMs: null };
  const { backend } = recordingBackend({
    "interaction.progress": ({ interactionId }) => ({ interactionId, acceptedAtMs: 1, deliveries: [progress] }),
  });
  const tracking = { session: { ...generation, sessionId: "session", workspaceId: "workspace" },
    backendId: "local", query: { schemaVersion: 1, authority: context.target.authority,
      interactionId: "message", participant: "author", readCapability: context.interactionCapability } };
  const wait = (until) => collectWait(parseWaitArguments(["--message", "receipt", "--until", until, "--timeout", "0"]), {
    tracking, backend, queryMessage: (options) => queryTrackedMessage({ ...options, querySession: async () => live }),
  });
  expect(await wait("observed")).toMatchObject({
    exitCode: 124, observation: { pendingDeliveryCount: 1, deliveries: [progress] },
    diagnostic: { wakeReasonCode: "provider_wake_signed_out", message: expect.stringContaining("signed out") },
  });
  delivery.state = "observed";
  progress.observedAtMs = 3;
  expect(await wait("acknowledged")).not.toHaveProperty("diagnostic");
});

test("a message wait names a draft-deferred wake when it times out", async () => {
  const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "1"]);
  let time = 0;
  const deliveries = [{ wake: { state: "queued_until_next_turn", reasonCode: "hmux_input_draft_pending" } }];
  const result = await collectWait(options, { backend, tracking: { query: { interactionId: "message" } }, now: () => time, pause: async ms => { time += ms; }, queryMessage: async () => ({ receipt: { observed: false, wakeTurnStarted: false, deliveries } }) });
  expect(result.exitCode).toBe(124);
  expect(result.diagnostic).toMatchObject({ reason: "wake_deferred", wakeReasonCode: "hmux_input_draft_pending" });
});

test("a tracked send names a held wake in its JSON output as in its text", () => {
  const agent = { id: "agent-1", name: "worker" };
  const deliveries = [{ wake: { state: "queued_until_next_turn", reasonCode: "hmux_input_draft_pending" } }];
  const input = { sessionId: "session", workspaceId: "workspace", receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/receipt.json", delivery: "accepted", deliveries } };
  const note = deferredWake(deliveries);
  const report = JSON.parse(formatDelivery(agent, input, { json: true }));
  expect(report).toMatchObject({ apiVersion: "dure.send/v1", ok: true, receipt: input.receipt, diagnostic: note });
  expect(formatDelivery(agent, input, { json: false })).toContain(note.message);
  const woken = { ...input, receipt: { ...input.receipt, deliveries: [{ wake: { state: "triggered", effectRef: "effect" } }] } };
  expect(JSON.parse(formatDelivery(agent, woken, { json: true }))).not.toHaveProperty("diagnostic");
  expect(formatDelivery(agent, woken, { json: false })).not.toContain(note.message);
});

const refusal = (code, reasonCode, disposition = "terminal") =>
  new BackendTransportError("backend_transport_remote_error", { details: { code, ...(reasonCode ? { reasonCode } : {}), disposition } });

test("a backend refusal that stored nothing is a definite failure and leaves no receipt", async () => {
  const options = fixture();
  const request = vi.fn(async (_, method) => {
    if (method.startsWith("dispatch.context")) return context;
    if (method === "interaction.progress") throw refusal("orchestration_record_not_found");
    throw refusal("orchestration_request_invalid", "control_character");
  });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.code).toBe("message_submission_refused");
  expect(error.deliveryState).toBe("not_sent");
  expect(error.message).toContain("orchestration_request_invalid: control_character");
  expect(error.message).toContain("Nothing was stored");
  expect(error.message).not.toContain("do not resend");
  // One open, settled by the exact read of the query it retained; never a second open.
  expect(request.mock.calls.map(([, method]) => method)).toEqual(["dispatch.context.get.exact-session", "interaction.message.open.exact-session", "interaction.progress"]);
  expect(request.mock.calls[2][2].interactionId).toBe(request.mock.calls[1][2].interactionId);
  expect(fs.readdirSync(path.join(options.environment.DURE_HOME, "message-receipts"))).toEqual([]);
});

test("a tracking file that cannot be kept sends nothing", async () => {
  const options = fixture();
  // A file where its directory belongs: the CLI cannot keep the file there.
  fs.writeFileSync(path.join(options.environment.DURE_HOME, "message-receipts"), "");
  const request = vi.fn(async (_, method) => { if (method.startsWith("dispatch.context")) return context; throw new Error("unreachable"); });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error).toMatchObject({ code: "dure_send_untracked", deliveryState: "not_sent" });
  expect(error.message).toBe("Could not keep the message's tracking file (EEXIST). Nothing was sent.");
  expect(request.mock.calls.map(([, method]) => method)).toEqual(["dispatch.context.get.exact-session"]);
});

test("a backend refusal after the message was stored reports the accepted message", async () => {
  const options = fixture();
  const delivery = { receiptId: "delivery", wake: { state: "uncertain" } };
  const request = vi.fn(async (_, method, body) => {
    if (method.startsWith("dispatch.context")) return context;
    if (method === "interaction.progress") return { interactionId: body.interactionId, deliveries: [{ delivery, observedAtMs: null, acknowledgedAtMs: null }] };
    throw refusal("orchestration_wake_receipt_missing", undefined, "retry_same");
  });
  const result = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request });
  expect(result.receipt).toMatchObject({ kind: "durable_message", delivery: "accepted", deliveries: [delivery] });
  expect(readMessageTracking(result.receipt.receiptPath).query.interactionId).toBe(result.receipt.interactionId);
});

test("a refusal whose stored state cannot be read stays unknown and keeps its receipt", async () => {
  const options = fixture();
  const request = vi.fn(async (_, method) => {
    if (method.startsWith("dispatch.context")) return context;
    if (method === "interaction.progress") throw new BackendTransportError("backend_transport_timeout");
    throw refusal("orchestration_store_unavailable", "adapter_busy", "retry_same");
  });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.code).toBe("message_submission_unknown");
  expect(error.deliveryState).toBe("outcome_unknown");
  expect(error.message).toContain("orchestration_store_unavailable: adapter_busy");
  expect(readMessageTracking(error.receiptPath).backendId).toBe("local");
});

test("an open that timed out after the backend stored the message reports the accepted message", async () => {
  const options = fixture();
  const delivery = { receiptId: "delivery", wake: { state: "pending" } };
  const request = vi.fn(async (_, method, body) => {
    if (method.startsWith("dispatch.context")) return context;
    if (method === "interaction.progress") return { interactionId: body.interactionId, deliveries: [{ delivery, observedAtMs: null, acknowledgedAtMs: null }] };
    throw new BackendTransportError("backend_transport_timeout");
  });
  const result = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request });
  expect(result.receipt).toMatchObject({ kind: "durable_message", delivery: "accepted", deliveries: [delivery] });
  expect(request.mock.calls.map(([, method]) => method)).toEqual(["dispatch.context.get.exact-session", "interaction.message.open.exact-session", "interaction.progress"]);
  expect(request.mock.calls[2][2].interactionId).toBe(result.receipt.interactionId);
  // The open had the backend's whole deadline; the read that settles it is one short read.
  expect(request.mock.calls[1][3]?.deadlineMs).toBeUndefined();
  expect(request.mock.calls[2][3]).toEqual({ deadlineMs: 2500 });
  expect(readMessageTracking(result.receipt.receiptPath).query.interactionId).toBe(result.receipt.interactionId);
});

test("an open that timed out before the message was stored stays unknown, since the backend may still store it", async () => {
  const options = fixture();
  const request = vi.fn(async (_, method) => {
    if (method.startsWith("dispatch.context")) return context;
    if (method === "interaction.progress") throw refusal("orchestration_record_not_found");
    throw new BackendTransportError("backend_transport_timeout");
  });
  const error = await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", { ...options, request }).catch((caught) => caught);
  expect(error.code).toBe("message_submission_unknown");
  expect(error.deliveryState).toBe("outcome_unknown");
  expect(error.message).toContain("backend_transport_timeout");
  expect(error.message).toContain("do not resend");
  expect(error.message).toContain(`dure wait --message ${JSON.stringify(error.receiptPath)}`);
  expect(readMessageTracking(error.receiptPath).backendId).toBe("local");
  expect(request.mock.calls.filter(([, method]) => method.startsWith("interaction.message.open"))).toHaveLength(1);
});

test("a message the backend never stored ends its wait as failed instead of unknown", async () => {
  const tracking = { session: { ...generation, sessionId: "session", workspaceId: "workspace" }, backendId: "local", query: { interactionId: "message" } };
  const querySession = vi.fn();
  const error = await queryTrackedMessage({ tracking, backend, querySession, request: async () => { throw refusal("orchestration_record_not_found"); } }).catch((caught) => caught);
  expect(error.code).toBe("message_not_stored");
  expect(querySession).not.toHaveBeenCalled();
  const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "5"]);
  const result = await collectWait(options, { backend, tracking, now: () => 0, pause: async () => {}, queryMessage: async () => { throw error; } });
  expect(result).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_message_not_stored" } });
  expect(result.error.message).toContain("was not stored");
});

test("a tracked send to a target its backend knows no Agent by says it is neither an Agent nor a Session", async () => {
  const options = { ...fixture(), querySession: vi.fn(async () => ({ error: { code: "backend_transport_remote_error", remoteCode: "hmux_session_query_failed" } })) };
  const request = vi.fn();
  await expect(sendTrackedMessage({ sessionId: "mac-lead" }, "hello", { ...options, request, notAgent: "No Agent on backend local matches mac-lead." }))
    .rejects.toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent", message:
      "No Agent on backend local matches mac-lead. Looking up mac-lead as a Session ID failed too (hmux_session_query_failed). " +
      "Input was not sent. If it is a Session ID, retry: a busy Host can also fail the lookup, so this does not show that " +
      "the Session exited." });
  expect(request).not.toHaveBeenCalled();
});

test.each([
  ["batched_until_digest", "lead gets it in its next digest, within 10 min."],
  ["quiet_until_next_wake", "Kept in lead's inbox without waking it; lead reads it when it next works."],
])("a %s receipt describes an accepted message without suggesting urgency", (reasonCode, message) => {
  const wake = { state: "queued_until_next_turn", reasonCode };
  const receipt = { kind: "durable_message", receiptPath: "file", delivery: "accepted", deliveries: [{ wake }] };
  const output = (json) => formatDelivery({ name: "lead", id: "agent-1" }, { receipt, batchMs: 600000 }, { json });
  expect(output(false)).toBe('Message accepted. ' + message + '\nTrack: dure wait --message "file" --json\n');
  expect(JSON.parse(output(true))).toMatchObject({ apiVersion: "dure.send/v1", receipt,
    diagnostic: { reason: "wake_deferred", wakeReasonCode: reasonCode, message } });
  expect(inboxReadWakeNotice(receipt.deliveries)).toBeUndefined();
});

test("a wait reports a scheduled digest as intentional", async () => {
  const opts = parseWaitArguments(["--message", "file", "--timeout", "0"]);
  const wake = { state: "queued_until_next_turn", reasonCode: "batched_until_digest" };
  const report = await collectWait(opts, { backend, tracking: { name: "lead", query: { interactionId: "message" } },
    queryMessage: async () => ({ receipt: { batchMs: 600000, deliveries: [{ delivery: { wake } }] } }) });
  expect(report.diagnostic.message).toBe("Held for lead's digest, within 10 min.");
});

test("quiet never falls back to typing when the Session has no inbox", async () => {
  const options = fixture();
  options.backend = { profile: { ...backend.profile, expected: { capabilities: ["orchestration.interaction.wake_urgency_v1"] } } };
  const request = vi.fn(async () => { throw new BackendTransportError("backend_transport_remote_error", {
    details: { code: "orchestration_generation_conflict", reasonCode: "session_dispatch_unassigned", disposition: "terminal" },
  }); });
  await expect(sendTrackedMessage({ sessionId: "session" }, "report", { ...options, request, wakeUrgency: "quiet" }))
    .rejects.toThrow("--quiet needs a durable inbox because Dure can only type into this terminal.");
  expect(request).toHaveBeenCalledTimes(1);
});

test("a quiet send uses the resting generation without a live lookup and preserves its private read authority", async () => {
  const options = fixture();
  options.backend = { profile: { ...backend.profile, expected: { capabilities: ["orchestration.interaction.wake_urgency_v1"] } } };
  const session = { ...generation, sessionId: "old", workspaceId: "desk", providerId: "codex" };
  const wake = { state: "queued_until_next_turn", reasonCode: "quiet_until_next_wake" };
  const request = vi.fn(async (_, method) => method.startsWith("dispatch.") ? context : { deliveries: [{ wake }] });
  const result = await sendTrackedMessage({}, "report", { ...options, name: "lead", request,
    wakeUrgency: "quiet", restingAgentId: "lead-1", restingSession: session });
  expect(options.querySession).not.toHaveBeenCalled();
  expect(request.mock.calls.map(([, m]) => m)).toEqual(["dispatch.context.get.exact-session", "interaction.message.open.exact-session"]);
  expect(request.mock.calls[1][2]).toMatchObject({ session, restingAgentId: "lead-1", wakeUrgency: "quiet" });
  expect(readMessageTracking(result.receipt.receiptPath)).toMatchObject({ session, name: "lead" });
});

test("an open confirmed after a lost reply still reports the window", async () => {
  const options = fixture();
  const request = async (_, method, body) => {
    if (method.startsWith("dispatch.")) return context;
    if (method === "interaction.progress") return { interactionId: body.interactionId, batchMs: 30000,
      deliveries: [{ delivery: { wake: { state: "queued_until_next_turn", reasonCode: "batched_until_digest" } } }] };
    throw new Error("connection lost");
  };
  const result = await sendTrackedMessage({ sessionId: "session" }, "news", { ...options, request });
  expect(formatDelivery({ name: "lead" }, result, {})).toContain("within 30 s.");
});

test("a waiting sender sees the digest deadline without a stall warning", async () => {
  const options = fixture();
  const wake = { state: "queued_until_next_turn", reasonCode: "batched_until_digest" };
  const sent = await sendTrackedMessage({ sessionId: "session" }, "news", { ...options, name: "lead",
    request: async (_, method) => method.startsWith("dispatch.") ? context : { batchMs: 600000, deliveries: [{ wake }] } });
  const output = vi.fn();
  const queryMessage = async () => ({ receipt: { batchMs: 600000, deliveries: [{ delivery: { wake } }] } });
  const code = await runWaitCommand(["--message", sent.receipt.receiptPath, "--timeout", "0"],
    { resolveContext: async () => ({ backend, queryMessage }), output });
  expect(code).toBe(124);
  expect(output).toHaveBeenCalledWith("Held for lead's digest, within 10 min.\n");
});

test("quiet refuses a standalone terminal before requesting a message context", async () => {
  const options = fixture();
  options.backend = { profile: { ...backend.profile, expected: { capabilities: ["orchestration.interaction.wake_urgency_v1"] } } };
  options.querySession.mockResolvedValue({ session: { ...live.session, runtime: { sessionClass: "standalone" } } });
  const request = vi.fn();
  await expect(sendTrackedMessage({ sessionId: "session" }, "report", { ...options, request, wakeUrgency: "quiet" }))
    .rejects.toThrow("--quiet needs a durable inbox because Dure can only type into this terminal.");
  expect(request).not.toHaveBeenCalled();
});
