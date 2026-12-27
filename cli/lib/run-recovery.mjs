import { dureCommandLine } from "./dure-command-line.mjs";
import { BACKEND_RECOVERY, formatRecoveryOutcome, recoveryGuidance, restartNowLines } from "./managed-rehost-preview.mjs";
import { runCommandLine, withAgentId } from "./run-reference.mjs";
import { resumeLoginSteps } from "./runtime-source-busy.mjs";

/** How to continue a conversation in the Agent that has it now (`heldBy` of
 * a refused Resume): open it while its session runs, resume it once that
 * ended, and look first when Hmux didn't say. */
export const conversationHolderSteps = (heldBy, backendId) => {
  if (!heldBy) return [];
  const holder = { selector: heldBy.agentId, backendId };
  const open = `Open: ${runCommandLine(holder, "open")} --space <space-id>`;
  if (heldBy.state === "running") return [open];
  if (heldBy.state === "ended") return [`Resume: ${runCommandLine(holder, "resume", "--confirm-restart")}`];
  return [`Status: ${runCommandLine(holder, "show")}`, open];
};

/** What to run next about a restart the backend keeps trying by itself. */
export const waitingRestartSteps = ({ status }) => [`Status: ${dureCommandLine(status)}`,
  "Running the restart again is not needed."];

/** What to run next about one recovery. A preview is applied by name, and so
 * is a recovery that is safe to repeat. Once any other operation may have been
 * admitted, only its exact command continues it without starting another. */
export function runRecoverySteps(recovery, reference) {
  const { continuation, state } = recovery;
  if (!continuation || (recovery.ok && state !== "preview")) return [];
  // The conversation went on in another session: only its Agent continues it,
  // and nothing of this Agent's restart is left to finish or retry.
  if (state === "refused" && recovery.writer) return conversationHolderSteps(recovery.heldBy, reference.backendId);
  if (state === "waiting") return waitingRestartSteps(continuation);
  const guidance = recoveryGuidance(continuation);
  if (continuation.finish) return [
    guidance && continuation.retained ? guidance
      : "Finish waits for this restart and publishes it once; it never starts another. Repeat it until it succeeds.",
    `Finish: ${dureCommandLine(continuation.finish)}`,
  ];
  const kind = BACKEND_RECOVERY[continuation.kind];
  const resume = runCommandLine(reference, "resume",
    ...(continuation.permissionOverride ? ["--permission-override", continuation.permissionOverride] : []), "--confirm-restart");
  if (state === "preview") return [
    guidance ?? "This restarts the Agent's provider on the same conversation.",
    `${kind?.label ?? "Start"}: ${resume}`,
    ...(continuation.restartNow ? restartNowLines(continuation) : []),
  ];
  // A running Agent the backend refused to restart between turns. One refused
  // for its conversation has no restart now that could help, and a Resume
  // refused for its own login names its own step.
  if (state === "refused") {
    return continuation.restartNow ? restartNowLines(continuation) : resumeLoginSteps(recovery.error, reference);
  }
  // The backend answered that nothing started; a new resume reads it again.
  if (state === "failed") return [`Status: ${runCommandLine(reference, "show")}`, `Resume again: ${resume}`];
  return [
    // Only Hmux knows how far a native restart got.
    `Status: ${kind ? runCommandLine(reference, "show") : dureCommandLine(continuation.status)}`,
    `Retry after checking status: ${kind?.repeatable ? resume : dureCommandLine(continuation.retry)}`,
    // A native retry leaves its binding to a publication of its own.
    ...(continuation.publish ? [`Publish once it completed: ${dureCommandLine(continuation.publish)}`] : []),
  ];
}

export function formatRunRecovery(recovery, reference) {
  const execution = recovery.continuation?.kind?.startsWith("runtime_")
    ? `backend ${recovery.backendExecution ?? "not_requested"}` : `native ${recovery.nativeExecution}`;
  return withAgentId([
    `${reference.name}: ${recovery.state} (${execution})`,
    ...(recovery.publication ? [`Binding publication: ${recovery.publication}`] : []),
    ...formatRecoveryOutcome(recovery),
    ...(recovery.conversationId ? [`Conversation: ${recovery.conversationId}`] : []),
    ...runRecoverySteps(recovery, reference),
  ], reference);
}
