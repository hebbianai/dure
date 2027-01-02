import { QUIET_NEEDS_INBOX, WAKE_POLICY } from "./inbox-wake-policy.mjs";
import { ownerOnly } from "./owner-file.mjs";
import fs from "node:fs";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { ensureAppRoot } from "./app-control-location.mjs";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { createOrchestrationRequest, isOrchestrationResponse } from "./contracts/orchestration-envelope.mjs";
import { integrationCommand } from "./integration-commands-help.mjs";
import { INSTALLABLE_PROVIDERS, ORCHESTRATION_INTEGRATION_PROVIDERS } from "./orchestration-integration-target.mjs";
import { orchestrationFailureDetail } from "./orchestration-failure.mjs";
import { LIMIT_MENU_WAKE_REASON } from "./deferred-wake.mjs";
import { trackedMessageTimeline } from "./delivery-timeline.mjs";
import { backgroundAtSend, notAgentNorSession } from "./exact-session-input.mjs";
import { readRecoveryWaits, sessionLimitResetMs } from "./recovery-waits.mjs";
import { requireSendBackend } from "./send-backend-refusal.mjs";
import { OUTCOME_UNKNOWN, SendFailure, sendTargetUnavailable } from "./send-failure.mjs";
import { sessionExitedError } from "./send-target-session.mjs";
import { collectSessionQuery } from "./session-query.mjs";
import { sameGeneration } from "./session-runtime-projection.mjs";
import { shortId } from "./short-id.mjs";

const TRACKED_CAPABILITIES = ["orchestration.invoke", "orchestration.interaction.progress_v1"];

/** Without `deadlineMs`, a request has the backend profile's deadline. A
 * message open needs it: the backend answers only after it has stored the
 * message and written its wake to the target's terminal, which can take
 * seconds (#1219). Waiting and checking a launch bound their own reads. */
async function invoke(backend, method, body, { deadlineMs, signal } = {}) {
  if (backend?.error) throw backend.error;
  const response = await performBackendProfileRequest(backend.profile, {
    operation: "orchestration.invoke", body: createOrchestrationRequest({ method, body }),
    requiredCapabilities: body.wakeUrgency || body.restingAgentId ? [...TRACKED_CAPABILITIES, WAKE_POLICY] : TRACKED_CAPABILITIES,
  }, { ...backend.transportOptions, deadlineMs, signal });
  if (!isOrchestrationResponse(response.result, method)) throw new Error("Invalid message observation receipt");
  return response.result.receipt;
}

/** Typed codes only; backend messages may carry private paths. */
function refusalReason(error) {
  const detail = backendTransportErrorReport(error).error;
  return [detail.remoteCode ?? detail.code, detail.reasonCode].filter(Boolean).join(": ");
}

export const MESSAGE_NOT_STORED = "message_not_stored";
const CONTEXT_UNAVAILABLE = "dure_send_context_unavailable";

/** One exact read that settles a failed open, as long as one default
 * `dure wait --message` read. The open may have taken the backend's whole
 * deadline; a read writes no wake, so it never needs that long. */
const MESSAGE_READ_DEADLINE_MS = 2_500;

/** The exact read of a tracked message. The backend commits an interaction with
 * its Event and answers a missing one as a terminal not-found, so once the open's
 * request has ended, that answer proves the message was never stored. */
async function readMessageProgress(backend, query, options, request) {
  try {
    return await request(backend, "interaction.progress", query, options);
  } catch (error) {
    if (backendTransportErrorReport(error).error.remoteCode !== "orchestration_record_not_found") throw error;
    throw Object.assign(new Error("The backend has no message for this receipt: it was not stored and will not be delivered."), { cause: error, code: MESSAGE_NOT_STORED });
  }
}

export const MESSAGE_TRACKING = "dure.message-tracking/v1";

/** A tracked send to a Chat agent: its input in the agent's conversation,
 * which chat-input-tracking.mjs sends and reads again. */
export const CHAT_INPUT_TRACKING = "dure.chat-input-tracking/v1";

const nonEmptyStrings = (...values) => values.every((value) => typeof value === "string" && value.length > 0);

function validChatInputTracking(value) {
  return nonEmptyStrings(value.backendId, value.agentId, value.interactionSessionId, value.messageIds?.direct,
    value.messageIds?.queued, value.cursor?.epoch) &&
    Number.isSafeInteger(value.cursor.sequence) && Number.isSafeInteger(value.sentAtMs) &&
    (value.runningTurn === null || nonEmptyStrings(value.runningTurn?.turnId, value.runningTurn?.clientMessageId));
}

/** The tracking file `dure send --track` kept: an inbox message's, or a
 * Chat agent's conversation input's (apiVersion CHAT_INPUT_TRACKING). */
export function readMessageTracking(file) {
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.size > 32768 || !ownerOnly(stat, process.platform, stat.uid)) throw new Error("Message tracking requires a private regular receipt file (mode 0600).");
  const value = JSON.parse(fs.readFileSync(file, "utf8"));
  if (value.apiVersion === CHAT_INPUT_TRACKING && validChatInputTracking(value)) return value;
  if (value.apiVersion !== MESSAGE_TRACKING || !value.session || !value.query ||
      typeof value.backendId !== "string" || typeof value.query.interactionId !== "string" ||
      typeof value.query.readCapability !== "string") throw new Error("Invalid message tracking file");
  return value;
}

/** Keeps a tracked send's exact read authority in a new private file (0600)
 * among the CLI's message receipts, and returns its path. */
/** Keeps a message's private tracking file, before the message is sent: a
 * file that cannot be kept sends nothing. */
export function writeMessageTracking({ environment, name, value }) {
  try {
    const root = path.dirname(resolveBackendProfilesPath({ environment }));
    ensureAppRoot(root);
    const directory = path.join(root, "message-receipts");
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    const receiptPath = path.join(directory, `${name}.json`);
    fs.writeFileSync(receiptPath, JSON.stringify(value), { flag: "wx", mode: 0o600 });
    return receiptPath;
  } catch (error) {
    throw new SendFailure("dure_send_untracked",
      `Could not keep the message's tracking file (${error?.code ?? "write_failed"}). Nothing was sent.`, { cause: error });
  }
}

const MESSAGE_SENDER_CAPABILITY = "orchestration.interaction.sender_v1";
const MESSAGE_REPLACE_KEY_CAPABILITY = "orchestration.interaction.replace_key_v1";

function advertises(backend, capability) {
  return backend?.profile?.expected?.capabilities?.includes(capability) === true;
}

/** Who the message is sent for, as this CLI knows it: the exact Session it
 * runs in, the --from label and the --replaces key. A backend that records
 * senders resolves the Session to its Agent; an older one is sent none of
 * them. Like the header, this is not an authenticated identity. */
function senderClaim(backend, { session, label, replaceKey } = {}) {
  if (!advertises(backend, MESSAGE_SENDER_CAPABILITY)) return undefined;
  const claim = { ...(session ? { session } : {}), ...(label !== undefined ? { label } : {}),
    ...(replaceKey !== undefined ? { replaceKey } : {}) };
  return Object.keys(claim).length ? claim : undefined;
}

// --backend always tracks a terminal message. An unassigned Session may
// still be starting, so check the installation before suggesting a change.
function remoteInboxWarning(detail, profile, provider) {
  if (profile.transport?.kind !== "ssh" || detail.remoteCode !== "orchestration_generation_conflict" ||
      detail.reasonCode !== "session_dispatch_unassigned") return;
  if (!ORCHESTRATION_INTEGRATION_PROVIDERS.includes(provider)) {
    return { code: detail.reasonCode, message: "This provider has no Dure inbox integration. " +
      "dure send --backend cannot reach this running terminal agent." };
  }
  const setup = INSTALLABLE_PROVIDERS.includes(provider)
    ? ` Check the server with \`${integrationCommand("status", provider, profile.id)}\`. ` +
      `If missing, a person can approve global settings with \`${integrationCommand("install", provider, profile.id)}\` ` +
      "before the next session starts."
    : "";
  return { code: detail.reasonCode, message: "This terminal agent has no inbox yet. " +
    "dure send --backend needs it to reach this running agent." + setup };
}

function messageContext(backend, session, request, options) {
  return request(backend, "dispatch.context.get.exact-session", { schemaVersion: 1, session }, options);
}

/** Check only the launched generation, once. A failed read says nothing
 * about the inbox unless the backend explicitly reports it unassigned. */
export async function checkRemoteInbox(backend, session, request = invoke) {
  if (!session || backend?.profile?.transport?.kind !== "ssh" || !INSTALLABLE_PROVIDERS.includes(session.providerId) ||
      !TRACKED_CAPABILITIES.every((capability) => advertises(backend, capability))) return;
  try {
    await messageContext(backend, session, request, { deadlineMs: MESSAGE_READ_DEADLINE_MS });
  } catch (error) {
    return remoteInboxWarning(backendTransportErrorReport(error).error, backend.profile, session.providerId);
  }
}

/** Reads the target session's limit reset time only when a queued wake waits
 * on Antigravity's limit menu, so normal sends make no extra backend call. */
async function resolveLimitMenuResetMs(live, deliveries, { backend, readWaits, deadlineMs, signal }) {
  const waitingForLimitMenu = Array.isArray(deliveries) && deliveries.some((entry) => {
    const wake = (entry?.delivery ?? entry)?.wake;
    return wake?.state === "queued_until_next_turn" && wake?.reasonCode === LIMIT_MENU_WAKE_REASON;
  });
  if (!waitingForLimitMenu) return null;
  const attached = sessionLimitResetMs(live, null);
  if (attached !== null) return attached;
  const answer = await readWaits(backend, { deadlineMs, signal });
  return sessionLimitResetMs(live, answer);
}

/** The file retains only the exact read authority, never a second delivery state machine. */
export async function sendTrackedMessage(target, text, { backend, hmuxCommand, title, sender, name, wakeUrgency, restingSession, restingAgentId, notAgent, environment = process.env, querySession = collectSessionQuery, request = invoke, readWaits = readRecoveryWaits } = {}) {
  requireSendBackend(backend);
  if ((wakeUrgency || restingAgentId) && !advertises(backend, WAKE_POLICY)) {
    throw sendTargetUnavailable("Update the backend to choose how a message wakes this agent.");
  }
  // A sender that asked to replace must never believe it did: an older
  // backend would keep both messages' wakes.
  if (sender?.replaceKey !== undefined && !advertises(backend, MESSAGE_REPLACE_KEY_CAPABILITY)) {
    throw new SendFailure("dure_send_replace_key_unsupported", "The backend does not record replace keys, so --replaces cannot take effect. Update Dure where the backend runs, or send without --replaces. Nothing was sent.");
  }
  let session = restingSession, live;
  if (!session) {
    const report = await querySession({ action: "show", ...target, backend, hmuxCommand });
    live = report.session;
    // An exited Session keeps its exact generation but can no longer resolve a message context.
    if (!report.error && live?.liveness?.state === "exited") throw sessionExitedError(live.sessionId);
    if (report.error && notAgent) throw sendTargetUnavailable(notAgentNorSession(notAgent, target.sessionId, report.error));
    if (!report.error && wakeUrgency === "quiet" && live?.runtime?.sessionClass === "standalone") {
      throw new SendFailure(CONTEXT_UNAVAILABLE, QUIET_NEEDS_INBOX);
    }
    if (report.error || !live?.liveness?.exactGeneration || live.runtime?.sessionClass !== "managed") throw sendTargetUnavailable("Tracked send requires an observable exact managed Session. Nothing was sent.");
    session = { sessionId: live.sessionId, workspaceId: live.workspaceId, providerId: live.provider.id, ...live.runtime.generation };
  }
  let context;
  try {
    context = restingAgentId
      ? await request(backend, "dispatch.context.get.exact-session", { schemaVersion: 1, session, restingAgentId })
      : await messageContext(backend, session, request);
  } catch (error) {
    // Nothing is opened before the context resolves. Report typed codes and
    // the guidance derived from them only; backend messages may carry private paths.
    const detail = orchestrationFailureDetail(error);
    if (wakeUrgency === "quiet" && detail.reasonCode === "session_dispatch_unassigned") {
      throw new SendFailure(CONTEXT_UNAVAILABLE, QUIET_NEEDS_INBOX);
    }
    const remote = remoteInboxWarning(detail, backend.profile, session.providerId);
    const guidance = remote?.message ?? (detail.message !== backendTransportErrorReport(error).error.message ? detail.message : null);
    const next = guidance ? `. ${guidance}` : "; check the target with dure ls --alive.";
    throw new SendFailure(CONTEXT_UNAVAILABLE, `The message context of Session ${shortId(session.sessionId)} is unavailable (${refusalReason(error)}). Nothing was sent${next}`, { cause: error });
  }
  const interactionId = `message.${randomUUID()}`;
  const query = { schemaVersion: 1, authority: context.target.authority, interactionId,
    participant: context.coordinatorGrant.participant, readCapability: context.interactionCapability };
  if (!query.readCapability || !context.endpointFence?.endpointRef) throw new SendFailure(CONTEXT_UNAVAILABLE, "Exact message context unavailable. Nothing was sent.");
  const receiptPath = writeMessageTracking({ environment, name: interactionId,
    value: { apiVersion: MESSAGE_TRACKING, backendId: backend.profile.id, session, query, name } });
  const accepted = async (deliveries, batchMs, acceptedAtMs) => {
    const limitResetsAtMs = live ? await resolveLimitMenuResetMs(live, deliveries, { backend, readWaits }) : null;
    return {
      sessionId: session.sessionId,
      workspaceId: session.workspaceId,
      ...(Number.isSafeInteger(acceptedAtMs) ? { acceptedAtMs } : {}),
      ...(live && backgroundAtSend(live)),
      ...(batchMs ? { batchMs } : {}),
      ...(limitResetsAtMs !== null ? { limitResetsAtMs } : {}),
      receipt: { kind: "durable_message", interactionId, receiptPath, delivery: "accepted", deliveries },
    };
  };
  const claim = senderClaim(backend, sender);
  const openedAtMs = Date.now();
  let failure;
  try {
    const receipt = await request(backend, "interaction.message.open.exact-session", {
      schemaVersion: 1, session, expectedEndpointRef: context.endpointFence.endpointRef,
      idempotencyKey: interactionId, interactionId, title, descriptionMarkdown: text, openedAtMs,
      ...(claim ? { sender: claim } : {}),
      ...(wakeUrgency && { wakeUrgency }), ...(restingAgentId && { restingAgentId }),
    });
    const acceptedAtMs = receipt.acceptedAtMs ?? receipt.interaction?.common?.createdAtMs ?? openedAtMs;
    return await accepted(receipt.deliveries, receipt.batchMs, acceptedAtMs);
  } catch (error) {
    failure = error;
  }
  // The request may have committed, so its exact query was kept before the write.
  // One exact read of that query settles what it can; it never resubmits.
  const stored = await storedDeliveries(backend, query, request);
  if (stored) return await accepted(stored.deliveries, stored.batchMs, stored.acceptedAtMs);
  // A backend answer means the request is no longer in flight, so only then does
  // a missing message prove it was never stored. A backend that did not answer
  // in time keeps working on the request and may still store it.
  if (stored === false && failure instanceof BackendTransportError && failure.code === "backend_transport_remote_error") {
    fs.rmSync(receiptPath, { force: true });
    throw new SendFailure("message_submission_refused", `The backend refused the message (${refusalReason(failure)}). Nothing was stored, so it is safe to send again once the cause is resolved.`, { cause: failure });
  }
  throw new SendFailure("message_submission_unknown", `Message submission outcome is unknown (${refusalReason(failure)}): the message may be delivered, so do not resend. Read its state now with dure wait --message ${JSON.stringify(receiptPath)} --timeout 0 --json.`, { deliveryState: OUTCOME_UNKNOWN, cause: failure, receiptPath });
}

/** One exact read of a message whose open failed: its deliveries when the
 * backend stored it, whatever the open's failure was (a backend that answers
 * late or drops the connection may have stored it first), `false` when the
 * backend has no such message, and `undefined` when the read itself fails. */
async function storedDeliveries(backend, query, request) {
  try {
    const progress = await readMessageProgress(backend, query, { deadlineMs: MESSAGE_READ_DEADLINE_MS }, request);
    if (progress.interactionId === query.interactionId && Array.isArray(progress.deliveries)) {
      return {
        deliveries: progress.deliveries.map((entry) => entry.delivery),
        batchMs: progress.batchMs,
        acceptedAtMs: progress.acceptedAtMs,
      };
    }
  } catch (error) {
    if (error.code === MESSAGE_NOT_STORED) return false;
  }
  return undefined;
}

// A wake prompt names the first 12 characters of its receipt digest
// (control-plane interaction_wake.rs); wakes from older runtimes named the whole receipt.
// A digest wake names one delivery for every held wake it covered, which progress
// reports as wakeNamedReceiptId, so its turn counts for each of them.
function namesDelivery(reference, delivery) {
  return namesReceipt(reference, delivery.delivery?.receiptId) || namesReceipt(reference, delivery.wakeNamedReceiptId);
}

function namesReceipt(reference, receiptId) {
  if (typeof reference !== "string" || typeof receiptId !== "string") return false;
  return reference === receiptId || reference === receiptId.replace(/^delivery-/, "").slice(0, 12);
}

export async function queryTrackedMessage({ tracking, backend, hmuxCommand, deadlineMs, signal, request = invoke, querySession = collectSessionQuery, readWaits = readRecoveryWaits }) {
  if (backend.profile.id !== tracking.backendId) throw new Error("Message receipt belongs to a different backend.");
  const receipt = await readMessageProgress(backend, tracking.query, { deadlineMs, signal }, request);
  if (receipt.interactionId !== tracking.query.interactionId || !Array.isArray(receipt.deliveries)) throw new Error("Message progress identity mismatch");
  const observed = receipt.deliveries.length > 0 && receipt.deliveries.every(d => d.observedAtMs !== null && d.observedAtMs !== undefined);
  const acknowledged = receipt.deliveries.length > 0 && receipt.deliveries.every(d => d.acknowledgedAtMs !== null && d.acknowledgedAtMs !== undefined);
  const report = await querySession({ action: "show", sessionId: tracking.session.sessionId, workspaceId: tracking.session.workspaceId, backend, hmuxCommand, deadlineMs, signal });
  const runtime = report.session?.runtime;
  const exact = report.session?.liveness?.exactGeneration && sameGeneration(tracking.session, runtime?.generation);
  const progress = exact ? runtime.agentRuntimeState?.progress : undefined;
  const turns = (progress?.report.message_turns ?? []).filter(t => receipt.deliveries.some(d => namesDelivery(t.delivery_receipt_id, d)));
  const pending = receipt.deliveries.filter(d => d.observedAtMs == null);
  const limitResetsAtMs = exact
    ? await resolveLimitMenuResetMs(report.session, pending, { backend, readWaits, deadlineMs, signal })
    : null;
  const nowMs = Date.now();
  const projected = {
    interactionId: receipt.interactionId, acceptedAtMs: receipt.acceptedAtMs, observed, acknowledged,
    wakeTurnStarted: turns.length > 0, wakeTurns: turns, dispatchState: receipt.dispatchState,
    ...(receipt.batchMs && { batchMs: receipt.batchMs }),
    deliveries: receipt.deliveries, pendingDeliveryCount: pending.length,
    oldestPendingAgeMs: Math.max(0, ...pending.filter(d => Number.isSafeInteger(d.queuedAtMs)).map(d => nowMs - d.queuedAtMs)),
    ...(limitResetsAtMs !== null ? { limitResetsAtMs } : {}),
    progress: progress ?? null,
    runtimeObservation: !report.session?.liveness?.exactGeneration ? "unavailable" : exact ? "current_generation" : "generation_changed",
  };
  return { receipt: { ...projected, timeline: trackedMessageTimeline(projected, { nowMs }) } };
}
