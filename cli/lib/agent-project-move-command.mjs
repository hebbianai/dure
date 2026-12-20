import { randomUUID } from "node:crypto";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { isAgentProjectMovePlan, isAgentProjectMoveReceipt } from "./contracts/agent-project-move.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runtimeRepairCommand } from "./managed-rehost-preview.mjs";
import { namedMessage, runCommandLine, withAgentId } from "./run-reference.mjs";
import { refusalLabel, withOwnLoginGuidance, withSourceBusyGuidance } from "./runtime-source-busy.mjs";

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
    const applied = Boolean(prepared && confirmRestart);
    const failure = withSourceBusyGuidance(backendRequestFailure(error, backend.profile));
    return { ...(prepared ?? base), ok: false, state: applied ? "unconfirmed" : "refused",
      execution: applied ? "unconfirmed" : "not_requested",
      // Only a refused preview is known to have changed nothing: an apply may
      // already have admitted the move before its login check (#2662).
      error: applied ? failure : withOwnLoginGuidance(failure) };
  }
}

export function formatAgentProjectMove(report, reference) {
  const move = report.plan?.workspaceMove;
  return withAgentId([
    `${reference.name}: project move ${report.state}`,
    ...(move ? [`From: ${move.sourceWorkspace.projectId} — ${move.sourceWorkspace.rootPath}`,
      `To: ${move.targetProject.projectId} — ${move.targetWorkspace.rootPath}`,
      `Conversation: ${report.plan.providerConversationRef}`, "Project files are preserved. This restarts an idle or stopped provider in the destination folder. Original checkout claims remain retained."] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ${namedMessage(report.error.message ?? "Move refused", reference)}`] : []),
    // The exact plan names its Agent, so a command that carries it stays exact.
    ...(report.continuation && report.state !== "completed" ? [`Apply/retry: ${dureCommandLine(report.continuation.apply)}`,
      `Status: ${runCommandLine(reference, "show")}`,
      `If status reports repair_required, resume in the source folder: ${runCommandLine(reference, "resume", "--confirm-restart")}`,
      "After response loss, inspect status and retain this exact plan; do not create another move."] : []),
  ], reference).join("\n");
}
