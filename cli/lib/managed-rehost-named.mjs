import { loadSessionClientProjection } from "./client-registry.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { collectManagedRehostCommand } from "./managed-rehost-command.mjs";
import {
  BACKEND_RECOVERY, collectManagedRehostPreview, formatManagedRecoveryCommands, formatNameCandidates,
  formatRecoveryOutcome, managedRehostFinishCommand, restartNowLines,
} from "./managed-rehost-preview.mjs";
import { collectManagedRehostPublication } from "./managed-rehost-publication.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { collectAgentRuntimeCommand, restartRefusedBeforeStop, wakeAgentRuntime } from "./agent-runtime-command.mjs";
import { recoverAgentConversation } from "./agent-conversation-recover.mjs";
import { ManagedRuntimeRecoveryIncompleteError } from "./managed-runtime-recovery.mjs";
import { isSourceBusyRefusal, resumeLoginSteps } from "./runtime-source-busy.mjs";
import { readSourceSession } from "./managed-rehost-source-host.mjs";
import { sessionAgentIds } from "./run-agent-selection.mjs";
import { conversationHolderSteps } from "./run-recovery.mjs";

/** Hmux's refusal of a rehost because another session wrote the conversation
 * after this Agent's: its writer claim names that session (#2958). */
const CONVERSATION_WRITER = new RegExp("^hmux_managed_rehost_target_conflict: " +
  "hmux_managed_conversation_writer_conflict: provider \\S+ conversation is already reserved by managed session " +
  "([^/\\s]+)/(\\S+)$");

/** The session a native refusal says writes the conversation now, or undefined. */
export function conversationWriter(native) {
  if (native?.code !== "hmux_managed_rehost_target_conflict") return undefined;
  const [, workspaceId, sessionId] = CONVERSATION_WRITER.exec(native.message ?? "") ?? [];
  return sessionId ? { sessionId, workspaceId } : undefined;
}

/** The one Agent other than `except` the backend binds to the writer's
 * session, and whether that session runs, or undefined when there is no
 * single one or nothing can say. */
async function conversationHolder({ writer, except, backend, requestBackend = performBackendProfileRequest, command, run }) {
  const owners = (await sessionAgentIds({ sessionId: writer.sessionId, backend, requestBackend }) ?? [])
    .filter((agentId) => agentId !== except);
  if (owners.length !== 1) return undefined;
  const session = await readSourceSession({ command, run, sessionId: writer.sessionId, workspaceId: writer.workspaceId });
  return { agentId: owners[0], ...writer, running: session?.health === "healthy" };
}

/** What a refused Resume says about the session that has its conversation. */
function heldElsewhereMessage(writer, holder) {
  const session = `session ${writer.workspaceId}/${writer.sessionId}`;
  if (!holder) {
    return `Another session, ${session}, wrote this conversation after this Agent's, so Hmux started nothing ` +
      "here. No single Agent is bound to it yet; find it with dure ls.";
  }
  return holder.running
    ? `Agent ${holder.agentId} runs this conversation now: its ${session} wrote it after this Agent's, so Hmux ` +
      "started nothing here. Open that Agent, below, to continue the conversation there."
    : `Agent ${holder.agentId} has this conversation now: its ${session} wrote it after this Agent's, so Hmux ` +
      "started nothing here. Resume that Agent instead, below.";
}

/** A Resume Hmux refused because the conversation went on elsewhere, leading
 * to the Agent that has it (`heldBy`) when one can be named. */
async function leadToConversationHolder(outcome, { except, backend, requestBackend, command, run }) {
  if (!outcome.writer) return outcome;
  // Naming the holder is a courtesy: a lookup that fails names nobody.
  const holder = await conversationHolder({ writer: outcome.writer, except, backend, requestBackend, command, run })
    .catch(() => undefined);
  return { ...outcome, ...(holder ? { heldBy: holder } : {}),
    error: { ...outcome.error, message: heldElsewhereMessage(outcome.writer, holder) } };
}

const MANAGED_REHOST_RUNNING_GUIDANCE =
  "Hmux is still applying this rehost; nothing new was submitted. Run Finish to wait for it again and publish it once, or check Status until it reports completed, then run Publish once. Do not start another operation.";

const REHOST_FINISH_HELP =
  "dure hmux rehost finish <agent-id> --from-session <original-session-id> --workspace ID --operation-id ID --confirm-restart [--backend ID] [--json]";

/** Still applying is neither finished nor failed (sysexits EX_TEMPFAIL), so a
 * caller that checks only the exit status cannot act on an unfinished restart. */
export const MANAGED_REHOST_RUNNING_EXIT_CODE = 75;

/** A restart is finished only after its native rehost and its binding publication. */
export function managedRecoveryExitCode(report, failureCode) {
  if (report.ok) return 0;
  return report.state === "running" ? MANAGED_REHOST_RUNNING_EXIT_CODE : failureCode;
}

/**
 * Finish one exact native operation: `start` admits it, `retry` only continues
 * one Hmux already holds. Publication needs the native completion and runs at
 * most once; its failure never repeats native execution.
 */
async function completeManagedRehost({
  action, agentId, operationId, sourceSessionId, sourceWorkspaceId, confirmRestart,
  expectedConversationId, requireHostAbsent, command, run, settle, backend, requestBackend,
}) {
  const execution = await collectManagedRehostCommand({
    action, sessionId: sourceSessionId, workspaceId: sourceWorkspaceId,
    operationId, confirmRestart, expectedConversationId, requireHostAbsent, command, run, settle,
  });
  if (!execution.ok) {
    // Hmux's definite answer that the conversation went on elsewhere: no
    // replacement started, and asking again changes nothing.
    const writer = conversationWriter(execution.error.native);
    return writer
      ? { ok: false, state: "refused", nativeExecution: "refused", publication: "not_requested", writer,
        error: execution.error }
      : { ok: false, state: "unknown", nativeExecution: "unknown", publication: "not_requested",
        error: execution.error };
  }
  if (execution.state === "running") {
    // Until publication the Agent's binding still names the retired source,
    // so this is not a finished restart.
    return { ok: false, state: "running", nativeExecution: "running",
      publication: "not_requested", nativeObservation: execution.observation,
      error: { code: "rehost_still_running",
        message: "The restart is not finished: Hmux is still applying the native rehost, and the Agent binding is not published yet." } };
  }
  const publication = await collectManagedRehostPublication({
    opts: {
      rest: ["rehost", "publish", agentId], operationId,
      fromSession: sourceSessionId, workspace: sourceWorkspaceId,
    },
    resolveBackend: async () => backend, requestBackend,
  });
  // The native rehost is complete either way; the restart is finished only
  // once the Agent binding names its successor.
  return {
    ok: publication.ok, state: "completed", nativeExecution: "completed", receipt: execution.receipt,
    publication: publication.publication,
    ...(publication.ok
      ? { publicationResult: publication.result }
      : { publicationError: publication.error, error: publication.error }),
  };
}

/** A restart whose target did not start: the backend parked it again, and
 * nothing runs until the next resume. */
const parkedRestart = (prepared, error) => {
  const reason = error.targetFailure ? ` (${error.targetFailure})` : "";
  return { ...prepared, ok: false, state: "failed", backendExecution: "failed", publication: "unchanged",
    error: { ...error, message: `The restart did not start the provider${reason}, so nothing is ` +
      "running now. dure runs resume tries again; if it fails the same way, report it with dure feedback." } };
};

/** One guarded restart of a running Agent, the one the app's Update agents
 * sends: the backend stops it once it rests and starts it on the installed
 * build, in the same conversation or fresh for one never given a message.
 * While it works the backend refuses; nothing then waits to try again, and
 * the preview's restart now stops its step. A refusal for its conversation
 * also stops nothing, but a restart now can't help there. */
async function restartBetweenTurns({ prepared, backend, requestBackend }) {
  const { restartNow, ...admitted } = prepared.continuation;
  const { expectedSourceRevision } = admitted;
  const report = await collectAgentRuntimeCommand({
    args: ["hibernate", prepared.agentId], expectedRevision: expectedSourceRevision,
    wakeAfterStop: true, resolveBackend: async () => backend, requestBackend,
  });
  if (isSourceBusyRefusal(report.error)) {
    return { ...prepared, ok: false, state: "refused", backendExecution: "refused", publication: "unchanged",
      error: { ...report.error, message: "Dure didn't restart this Agent, and nothing waits to try again. " +
        report.error.message } };
  }
  if (restartRefusedBeforeStop(report.error)) {
    return { ...prepared, continuation: admitted, ok: false, state: "refused", backendExecution: "refused",
      publication: "unchanged", error: { ...report.error, message: `Dure didn't restart this Agent. ${report.error.message}` } };
  }
  // Past a busy refusal the backend may have stopped the Agent's session, so
  // a restart now could start a second provider on its conversation.
  const after = { ...prepared, continuation: admitted };
  if (report.error?.remoteCode === "agent_runtime_repair_required") return parkedRestart(after, report.error);
  // Like the app, only a stable runtime at a later revision is restarted.
  const receipt = report.ok && report.result.state === "stable" ? report.result.receipt : undefined;
  if (!receipt || receipt.selectionRevision <= expectedSourceRevision) {
    return { ...after, ok: false, state: "unknown", backendExecution: "unconfirmed", publication: "unconfirmed",
      ...(report.ok ? { result: report.result } : {}),
      error: report.ok ? { code: "rehost_restart_unconfirmed",
        message: "The backend did not confirm the restarted runtime. Inspect with the retained status command before retrying the original request." }
        : report.error };
  }
  return { ...after, state: "completed", backendExecution: "completed", publication: "published",
    conversationId: receipt.providerConversationRef ?? null, result: report.result };
}

/** Compose the existing owners once; publication failure never repeats native execution.
 * `onlyIfEnded`, `conversationId` and `runtime` are the preview's. */
export async function collectManagedRehostNamed({
  opts, registry, agentId, resolveBackend, requestBackend, command, run, settle, onlyIfEnded, conversationId, runtime,
}) {
  let backend;
  const prepared = await collectManagedRehostPreview({
    opts, registry, agentId, requestBackend, command, run, onlyIfEnded, conversationId, runtime,
    resolveBackend: async () => {
      backend = await resolveBackend();
      return backend;
    },
  });
  if (!prepared.ok) return { ...prepared, publication: "not_requested" };
  if (BACKEND_RECOVERY[prepared.continuation.kind]?.transition) {
    if (!opts.confirmRestart) return { ...prepared, publication: "not_requested" };
    const { targetInteractionProfile, expectedSourceRevision, expectedOperationId, requestId } = prepared.continuation;
    const report = await collectAgentRuntimeCommand({
      args: ["switch", prepared.agentId, targetInteractionProfile === "native_cli" ? "terminal" : "chat"],
      expectedRevision: expectedSourceRevision, expectedOperationId, requestId,
      resolveBackend: async () => backend, requestBackend,
    });
    // The restart's own target did not start: the backend parked it again.
    if (report.error?.remoteCode === "agent_runtime_repair_required") return parkedRestart(prepared, report.error);
    const receipt = report.ok ? report.result.receipt : undefined;
    if (!receipt || receipt.authority?.interactionProfile !== targetInteractionProfile ||
        receipt.selectionRevision <= expectedSourceRevision) {
      return { ...prepared, ok: false, state: "unknown", backendExecution: "unconfirmed", publication: "unconfirmed",
        error: report.ok ? { code: "rehost_restart_unconfirmed",
          message: "The backend did not confirm the restarted runtime. Inspect with the retained status command before retrying the original request." }
          : report.error };
    }
    return { ...prepared, state: "completed", backendExecution: "completed", publication: "published",
      conversationId: receipt.providerConversationRef ?? null, result: report.result };
  }
  if (prepared.continuation.kind === "runtime_update") {
    if (!opts.confirmRestart) return { ...prepared, publication: "not_requested" };
    return restartBetweenTurns({ prepared, backend, requestBackend });
  }
  if (prepared.continuation.kind === "runtime_recover") {
    if (!opts.confirmRestart) return { ...prepared, publication: "not_requested" };
    const { expectedBinding, requestId } = prepared.continuation;
    const recovered = await recoverAgentConversation({ backend, expectedBinding, requestId, requestBackend });
    if (!recovered.ok) {
      return { ...prepared, ok: false, ...(recovered.refused
        ? { state: "refused", backendExecution: "refused", publication: "unchanged" }
        : { state: "unknown", backendExecution: "unconfirmed", publication: "unconfirmed" }), error: recovered.error };
    }
    // The same runtime means the backend found its provider running.
    return { ...prepared, state: "completed", backendExecution: "completed",
      publication: recovered.relaunched ? "published" : "unchanged", relaunched: recovered.relaunched,
      conversationId: recovered.binding.providerConversationRef ?? null, result: { binding: recovered.binding } };
  }
  if (prepared.continuation.kind === "runtime_wake") {
    if (!opts.confirmRestart) return { ...prepared, publication: "not_requested" };
    const { operationId, expectedJournalRevision, requestId } = prepared.continuation;
    try {
      const result = await wakeAgentRuntime({
        agentId: prepared.agentId, operationId, expectedJournalRevision, requestId, backend, requestBackend,
      });
      return { ...prepared, state: "completed", backendExecution: "completed",
        publication: "published", result };
    } catch (error) {
      if (error instanceof ManagedRuntimeRecoveryIncompleteError) {
        return { ...prepared, ok: false, state: error.observation.state,
          backendExecution: "unconfirmed", publication: "unconfirmed", result: error.observation,
          error: { code: "rehost_wake_incomplete",
            message: "The backend has not confirmed a stable resumed runtime. Inspect with the retained status command before retrying the original wake request." } };
      }
      return { ...prepared, ok: false, state: "unknown", backendExecution: "unknown",
        publication: "unconfirmed", error };
    }
  }
  const { operationId, sourceSessionId, sourceWorkspaceId, retained, sourceHost, expectedConversationId } =
    prepared.continuation;
  const outcome = await completeManagedRehost({
    action: retained ? "retry" : "start", agentId: prepared.agentId, operationId,
    sourceSessionId, sourceWorkspaceId, confirmRestart: opts.confirmRestart,
    // A gone Host cannot report its conversation; Hmux proves its absence first.
    expectedConversationId, ...(sourceHost === "absent" ? { requireHostAbsent: true } : {}),
    command, run, settle, backend, requestBackend,
  }).then((outcome) => leadToConversationHolder(outcome,
    { except: prepared.agentId, backend, requestBackend, command, run }));
  // Hmux holds this operation now: Finish waits on exactly it and publishes once.
  const held = outcome.state === "running" || (outcome.state === "completed" && !outcome.ok);
  return {
    ...prepared, ...outcome,
    ...(held ? { continuation: { ...prepared.continuation, finish: managedRehostFinishCommand({
      agentId: prepared.agentId, operationId, sourceSessionId, sourceWorkspaceId, backendId: backend.profile.id,
    }) } } : {}),
  };
}

/**
 * One command for a restart Hmux already holds: wait on the exact operation,
 * then publish it once. It never admits an operation, so repeating it cannot
 * restart the provider again.
 */
export async function collectManagedRehostFinish({
  opts, resolveBackend, requestBackend = performBackendProfileRequest, command, run, settle,
}) {
  const agentId = opts.rest[2];
  const { operationId, fromSession: sourceSessionId, workspace: sourceWorkspaceId } = opts;
  const base = { schemaVersion: 1, agentId, operationId, sourceSessionId, sourceWorkspaceId,
    nativeExecution: "not_requested", publication: "not_requested" };
  const failure = (error) => ({ ...base, ok: false, state: "refused", error });
  if (
    opts.rest.length !== 3 ||
    ![agentId, operationId, sourceSessionId, sourceWorkspaceId].every((id) => typeof id === "string" && id.trim()) ||
    !opts.confirmRestart || opts.fresh || opts.name || opts.agent ||
    opts.permissionMode !== undefined || opts.existingSessionId !== undefined ||
    opts.conversationId !== undefined || opts.credentialReference !== undefined ||
    opts.credentialGeneration !== undefined || opts.targetPanelId !== undefined ||
    opts.provider !== undefined || opts.cwd !== undefined
  ) {
    return failure({ code: "rehost_finish_request_invalid",
      message: `${REHOST_FINISH_HELP}\nFinish continues one exact operation Hmux holds; it never starts another.` });
  }
  let backend;
  try {
    backend = await resolveBackend();
  } catch (error) {
    return failure(backendRequestFailure(error));
  }
  if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
  // The operation lives in the local native journal; publish to the backend that owns this machine.
  if (backend.profile.transport?.kind !== "local") {
    return failure({ code: "rehost_finish_local_only",
      message: "Native rehost runs on its execution host. Finish it there." });
  }
  const outcome = await completeManagedRehost({
    action: "retry", agentId, operationId, sourceSessionId, sourceWorkspaceId, confirmRestart: true,
    command, run, settle, backend, requestBackend,
  }).then((outcome) => leadToConversationHolder(outcome, { except: agentId, backend, requestBackend, command, run }));
  return { ...base, ...outcome };
}

export async function runManagedRehostFinish(opts, resolveBackend, command) {
  const report = await collectManagedRehostFinish({ opts, resolveBackend, command });
  const identity = [report.sourceSessionId, "--workspace", report.sourceWorkspaceId, "--operation-id", report.operationId];
  const output = opts.json ? JSON.stringify(report) : [
    report.ok
      ? `${report.agentId}: restart finished (${report.receipt.sourceStopReceipt.sessionId} -> ${report.receipt.replacementReceipt.sessionId}, binding revision ${report.publicationResult.receipt.selectionRevision})`
      : report.state === "running"
        ? `${report.agentId}: rehost still running (operation ${report.operationId})\n${MANAGED_REHOST_RUNNING_GUIDANCE}`
        : `${report.error.remoteCode ?? report.error.code}: ${report.error.message ?? "Restart is not finished"}`,
    ...(report.state === "refused" ? conversationHolderSteps(report.heldBy, opts.backend) : [
      `Native execution: ${report.nativeExecution}. Binding publication: ${report.publication}.`,
      ...(report.publicationError
        ? ["Publication is unconfirmed. Retry publication only; the native rehost already completed."]
        : []),
      ...(report.ok ? [] : [
        `Finish: ${dureCommandLine(["hmux", "rehost", "finish", report.agentId, "--from-session", ...identity,
          "--confirm-restart", ...(opts.backend ? ["--backend", opts.backend] : []), "--json"])}`,
        `Status: ${dureCommandLine(["hmux", "rehost", "status", ...identity, "--json"])}`,
        `Publish: ${dureCommandLine(["hmux", "rehost", "publish", report.agentId, "--from-session", ...identity,
          ...(opts.backend ? ["--backend", opts.backend] : []), "--json"])}`,
      ]),
    ]),
  ].join("\n");
  (report.ok || report.state === "running" ? process.stdout : process.stderr).write(`${output}\n`);
  process.exitCode = managedRecoveryExitCode(report, 1);
}

export async function runManagedRehostNamed(opts, registryPath, resolveBackend, command) {
  const report = await collectManagedRehostNamed({
    opts, registry: loadSessionClientProjection({ registryPath }), resolveBackend, command,
  });
  const output = opts.json ? JSON.stringify(report) : formatManagedRehostNamed(report, opts.backend);
  (report.ok || report.state === "running" ? process.stdout : process.stderr).write(`${output}\n`);
  process.exitCode = managedRecoveryExitCode(report, 1);
}

/** `dure hmux rehost`'s text for a report, for the backend the person chose
 * (`backendId`), if any. */
export function formatManagedRehostNamed(report, backendId) {
  return [
    report.state === "running"
      ? `${report.agentId}: rehost still running\n${MANAGED_REHOST_RUNNING_GUIDANCE}`
      : report.ok
        ? report.continuation?.kind?.startsWith("runtime_")
          ? `${report.agentId}: ${BACKEND_RECOVERY[report.continuation.kind].label.toLowerCase()} ${report.state}` +
            (report.conversationId ? ` (conversation ${report.conversationId})` : "")
          : `${report.agentId}: rehost completed (${report.receipt.sourceStopReceipt.sessionId} -> ${report.receipt.replacementReceipt.sessionId})`
        : [`${report.error.remoteCode ?? report.error.code}: ${report.error.message}`,
          ...formatNameCandidates(report.error.candidates)].join("\n"),
    `${report.continuation?.kind?.startsWith("runtime_") ? `Backend execution: ${report.backendExecution ?? "not_requested"}` : `Native execution: ${report.nativeExecution}`}. Binding publication: ${report.publication}.`,
    ...formatRecoveryOutcome(report),
    ...(report.publicationError
      ? [`Publication is unconfirmed: ${report.publicationError.remoteCode ?? report.publicationError.code}. Retry publication only; the native rehost already completed.`]
      : []),
    // The backend answered that nothing started; its request would only replay that.
    // A Resume refused for its own login has no restart now that could help.
    ...(report.state === "failed" ? [] : report.state === "refused"
      ? (report.writer ? conversationHolderSteps(report.heldBy, backendId)
        : report.continuation?.restartNow ? restartNowLines(report.continuation)
          : resumeLoginSteps(report.error, { selector: report.agentId, backendId }))
      : formatManagedRecoveryCommands(report.continuation)),
  ].join("\n");
}
