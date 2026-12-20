import { randomUUID } from "node:crypto";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { endsAgentProjectMovePlan, isAgentProjectMovePlan, isAgentProjectMoveReceipt } from "./contracts/agent-project-move.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runtimeRepairCommand } from "./managed-rehost-preview.mjs";
import { namedMessage, runCommandLine, withAgentId } from "./run-reference.mjs";
import { refusalLabel, withOwnLoginGuidance, withSourceBusyGuidance } from "./runtime-source-busy.mjs";

/** Why the backend refused a plan that no longer matches its source or its
 * destination. */
const STALE_PLAN = "The session or the destination changed since this move was previewed, so the plan no longer " +
  "matches them. Nothing was stopped or moved. Preview the move again.";

/** An apply the backend refused before anything stopped with an answer that
 * ended its plan, in words; undefined for any other failure, whose outcome
 * the CLI can't know (#2662). That includes the agent's own login: the
 * backend prepares it before it admits a new move, and the same plan applies
 * once that login can be used. But a retry of a move it already admitted, or
 * an older backend, prepares it only after admission, and recovery then
 * finishes the move once that login can be used. */
function refusedApply(failure, { providerId, interactionProfile }) {
  const code = failure.remoteCode ?? failure.code;
  if (!endsAgentProjectMovePlan(code)) return undefined;
  return code === "agent_project_move_preview_stale" ? { ...failure, message: STALE_PLAN }
    : withSourceBusyGuidance(failure, providerId, interactionProfile, "preview");
}

/** The backend previews and journals the move. This adapter carries the exact
 * reviewed plan on retry; neither run provenance nor pane state is rewritten. */
export async function collectAgentProjectMove({ agentId, projectId, movePlan, confirmRestart, backend, requestBackend }) {
  const base = { agentId, projectId, execution: "not_requested" };
  let prepared;
  try {
    let plan;
    if (movePlan) {
      if (!confirmRestart || movePlan.length > 32768 || !/^[A-Za-z0-9_-]+$/.test(movePlan)) {
        throw Object.assign(new Error("Apply requires the exact preview plan and --confirm-restart."), { code: "project_move_plan_invalid" });
      }
      const envelope = JSON.parse(Buffer.from(movePlan, "base64url").toString("utf8"));
      if (envelope.backendId !== backend.profile.id) throw Object.assign(new Error("Keep the owning backend from preview."), { code: "project_move_backend_changed" });
      plan = envelope.plan;
    } else {
      if (confirmRestart) throw Object.assign(new Error("Preview first, then use its exact Apply command."), { code: "project_move_preview_required" });
      const { result } = await requestBackend(backend.profile, {
        operation: "agent_runtime.project_move.preview.v1", requiredCapabilities: ["agent_runtime.project_move.preview.v1", "agent_runtime.project_move.apply.v1"],
        body: { schemaVersion: 1, agentId, projectId, idempotencyKey: randomUUID() },
      }, backend.transportOptions);
      if (result?.schemaVersion !== 1 || result.requiresRestartConfirmation !== true) throw Object.assign(new Error("Invalid move preview."), { code: "project_move_response_invalid" });
      plan = result.plan;
    }
    if (!isAgentProjectMovePlan(plan, agentId, projectId)) throw Object.assign(new Error("Invalid move plan."), { code: "project_move_plan_invalid" });
    const encoded = Buffer.from(JSON.stringify({ backendId: backend.profile.id, plan })).toString("base64url");
    const apply = ["runs", "move", agentId, "--project", projectId, "--move-plan", encoded, "--confirm-restart", "--backend", backend.profile.id, "--json"];
    prepared = { ...base, ok: true, state: "preview", plan, continuation: {
      apply, retry: [...apply], rollback: runtimeRepairCommand({ agentId, interactionProfile: plan.targetInteractionProfile,
        sourceRevision: plan.source.revision, operationId: plan.operationId,
        idempotencyKey: `rollback-${plan.idempotencyKey}`, backendId: backend.profile.id }),
      status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
    } };
    if (!confirmRestart) return prepared;
    const { result } = await requestBackend(backend.profile, {
      requestId: plan.idempotencyKey, operation: "agent_runtime.project_move.apply.v1",
      requiredCapabilities: ["agent_runtime.project_move.apply.v1"],
      body: { schemaVersion: 1, plan, confirmRestart: true },
    }, backend.transportOptions);
    if (!isAgentProjectMoveReceipt(result, plan)) {
      throw Object.assign(new Error("Inspect the retained status command; the move was not confirmed."), { code: "project_move_receipt_mismatch" });
    }
    return { ...prepared, state: "completed", execution: "completed", result };
  } catch (error) {
    const failure = backendRequestFailure(error, backend.profile);
    // Refused before any plan was sent.
    if (!prepared) {
      return { ...base, ok: false, state: "refused",
        error: withOwnLoginGuidance(withSourceBusyGuidance(failure), "Nothing was stopped or moved.") };
    }
    const refused = refusedApply(failure, prepared.plan.source);
    if (!refused) {
      return { ...prepared, ok: false, state: "unconfirmed", execution: "unconfirmed", error: withOwnLoginGuidance(failure) };
    }
    return { ...prepared, ok: false, state: "refused", execution: "refused", error: refused,
      continuation: { preview: ["runs", "move", agentId, "--project", projectId, "--backend", backend.profile.id, "--json"] } };
  }
}

/** What to run next: after an answer that ended the plan, a new preview;
 * while the outcome may be unknown, the exact plan. */
function nextSteps(report, reference) {
  const { continuation } = report;
  if (continuation.preview) return [`Preview again: ${dureCommandLine(continuation.preview)}`];
  // The exact plan names its Agent, so a command that carries it stays exact.
  return [`Apply/retry: ${dureCommandLine(continuation.apply)}`,
    `Status: ${runCommandLine(reference, "show")}`,
    `If status reports repair_required, resume in the source folder: ${runCommandLine(reference, "resume", "--confirm-restart")}`,
    "After response loss, inspect status and retain this exact plan; do not create another move."];
}

export function formatAgentProjectMove(report, reference) {
  const move = report.plan?.workspaceMove;
  return withAgentId([
    `${reference.name}: project move ${report.state}`,
    ...(move ? [`From: ${move.sourceWorkspace.projectId} — ${move.sourceWorkspace.rootPath}`,
      `To: ${move.targetProject.projectId} — ${move.targetWorkspace.rootPath}`,
      `Conversation: ${report.plan.providerConversationRef}`, "Project files are preserved. This restarts an idle or stopped provider in the destination folder. Original checkout claims remain retained."] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ${namedMessage(report.error.message ?? "Move refused", reference)}`] : []),
    ...(report.continuation && report.state !== "completed" ? nextSteps(report, reference) : []),
  ], reference).join("\n");
}
