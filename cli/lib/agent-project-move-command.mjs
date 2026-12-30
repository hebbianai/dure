import { randomUUID } from "node:crypto";
import { readAgentRuntimeChangeOutcome, underWayMessage } from "./agent-runtime-command.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { agentProjectMoveChange, agentProjectMoveRefusal, endsAgentProjectMovePlan, isAgentProjectMovePlan,
  isAgentProjectMoveReceipt, moveBackgroundCommands, moveBackgroundDetails } from "./contracts/agent-project-move.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runtimeRepairCommand } from "./managed-rehost-preview.mjs";
import { namedMessage, runCommandLine, sentence, withAgentId } from "./run-reference.mjs";
import { shortId } from "./short-id.mjs";
import { ownLoginComesBack, ownLoginPending, ownLoginReason, refusalLabel, withOwnLoginGuidance, withSourceBusyGuidance }
  from "./runtime-source-busy.mjs";

const NOTHING_MOVED = "Nothing was stopped or moved.";

/** Why the backend refused a plan that no longer matches its source or its
 * destination. */
const STALE_PLAN = "The session or the destination changed since this move was previewed, so the plan no longer " +
  "matches them. Nothing was stopped or moved. Preview the move again.";

/** A move the backend can't make, by the contract's closed list: its cause,
 * that nothing was stopped or moved, then what to do (#2662). An Agent ID in them reads as the person's
 * selector (`namedMessage`). */
const CANNOT_MOVE = {
  already_there: () => "The agent is already in that project, so nothing was stopped or moved.",
  project_not_registered: ({ projectId, backend }) => "That project isn't registered on this backend, so nothing " +
    `was stopped or moved. Register its folder there with dure projects register ${projectId} --path ` +
    `<absolute-path> --backend ${backend.profile.id}, then preview the move again.`,
  history_unavailable: () => "Dure can't find this conversation's saved history, so nothing was stopped or " +
    "moved. If it's new, move it once it has answered.",
  kind_unsupported: () => "This kind of conversation can't move to another project yet, so nothing was stopped " +
    "or moved. Start a new agent there instead.",
  version_unsupported: () => "This agent's Claude Code can't move a Terminal conversation yet, so nothing was " +
    "stopped or moved. Switch it to Chat, then move it.",
  version_unchecked: () => "Dure couldn't check this agent's Claude Code, so nothing was stopped or " +
    "moved. Try again in a moment. If it still can't, switch the agent to Chat, then move it.",
  // Not in the agent's own terminal: what is typed there while Claude shows
  // its agents stays unsent input, which holds the move back.
  background_session: ({ commands: [first, stop], agentFolder }) => "Claude Code still runs this conversation, or a copy of " +
    "it, in the background, so nothing was stopped or moved. In another terminal on the agent's computer, " +
    `${stop ? `list its background sessions with ${first}, stop the one in ${agentFolder ? `"${agentFolder}"` : "the agent's folder"} with ${stop}`
      : `run ${first}`}, then preview the move again.`,
  source_changing: ({ agentId }) => "The agent's session is changing, stopping, waiting to be resumed, or " +
    "being removed, so nothing was stopped or moved. See where it stands with dure runs show " +
    `${agentId}, then preview the move again.`,
};
const PROJECT_ACCOUNTS_CANNOT_MOVE = {
  project_accounts_move_widens: ({ projectSelector }) =>
    `Project ${projectSelector} allows accounts that the current project does not allow. Only the person in the Dure app can move an agent to a wider account set. ${NOTHING_MOVED}`,
  project_accounts_not_allowed: ({ projectSelector }) =>
    `This agent's current account is not allowed for project ${projectSelector}. Only the person in the Dure app can change a project's allowed accounts. ${NOTHING_MOVED}`,
  project_accounts_unreadable: () =>
    `Dure could not read the allowed account set for one of these projects. ${NOTHING_MOVED}`,
};
const cannotMoveReason = (failure, move) => {
  const code = failure.remoteCode ?? failure.code;
  if (code === "project_accounts_not_allowed" && failure.message?.includes(" is kept for ")) {
    return failure.message;
  }
  return PROJECT_ACCOUNTS_CANNOT_MOVE[code]?.(move) ??
    CANNOT_MOVE[agentProjectMoveRefusal(code)]?.({ ...move,
      ...moveBackgroundDetails(failure), commands: moveBackgroundCommands(failure) });
};

/** A new preview of the same move, the next step after an answer that ends
 * its plan or names why it can't be made. */
const previewAgain = ({ agentId, projectId }, backend) =>
  ["runs", "move", agentId, "--project", projectId, "--backend", backend.profile.id, "--json"];

/** What follows a cause the move can't be made for: a new preview, after the
 * switch to Chat when only its Terminal conversation can't move, or may not
 * for as long as Claude Code can't be checked (#3893). */
const afterCannotMove = (failure, move, backend) => ({
  ...(["version_unsupported", "version_unchecked"].includes(agentProjectMoveRefusal(failure.remoteCode ?? failure.code)) ? {
    switchToChat: ["runtime", "switch", move.agentId, "chat", "--backend", backend.profile.id, "--json"] } : {}),
  preview: previewAgain(move, backend) });

/** An apply the backend refused before anything stopped with an answer that
 * ended its plan, in words; undefined for any other failure, whose outcome
 * the answer alone doesn't tell (#2662). */
function refusedApply(failure, { providerId, interactionProfile }) {
  const code = failure.remoteCode ?? failure.code;
  if (!endsAgentProjectMovePlan(code)) return undefined;
  return code === "agent_project_move_preview_stale" ? { ...failure, message: STALE_PLAN }
    : withSourceBusyGuidance(failure, providerId, interactionProfile, "preview", NOTHING_MOVED);
}

/** An apply refused with an answer that leaves open whether the backend
 * admitted the move, as the agent's runtime then shows it (#2662, #2877). A
 * refused login, for example, comes before a backend admits a new move, and
 * after it for an older backend or a move it had already admitted, which it
 * then finishes on its own once that login can be used. */
async function checkedApply(prepared, failure, { backend, requestBackend }) {
  const { plan } = prepared;
  const waiting = (message) => ({ ...prepared, ok: false, state: "waiting", execution: "admitted",
    error: { ...failure, message } });
  // The backend admitted it and waits for the old session's stop (#2662).
  const stop = underWayMessage(failure, "move");
  if (stop) return waiting(stop);
  const { outcome, observed } = await readAgentRuntimeChangeOutcome(failure, {
    agentId: plan.source.agentId, ...agentProjectMoveChange(plan), backend, requestBackend,
  });
  const reason = ownLoginReason(failure) ?? sentence(failure.message);
  if (outcome === "not_changed") {
    // A cause the move can't be made for is fixed, if at all, outside this
    // plan: a new preview follows. Nothing was admitted for it to repeat.
    const cannot = cannotMoveReason(failure, { ...prepared, backend });
    return { ...prepared, ok: false, state: "refused", execution: "refused",
      error: { ...failure, message: ownLoginReason(failure)
        ? withOwnLoginGuidance(failure, NOTHING_MOVED).message : cannot ?? `${reason} ${NOTHING_MOVED}` },
      ...(cannot ? { continuation: afterCannotMove(failure, prepared, backend) } : {}) };
  }
  // Only a login that comes back lets an admitted move finish by itself,
  // once the check its account's folder failed passes, when the backend
  // names that check. It names one only for a move it admitted, so a read
  // that failed takes its word (#2662).
  const pending = ownLoginPending(failure);
  if ((outcome === "under_way" || (pending && !observed)) && ownLoginComesBack(failure)) {
    return waiting(pending ? `The move to ${plan.workspaceMove.targetWorkspace.rootPath} is under way. It finishes once ${pending}`
      : `${reason} The move is under way: Dure finishes it on its own once that is resolved.`);
  }
  const underWay = underWayMessage(failure, "move", outcome);
  if (underWay) return waiting(underWay);
  if (outcome === "repair_required") {
    return { ...prepared, ok: false, state: "repair_required", execution: "failed", error: { ...failure,
      message: `${reason} The session stopped, but it did not start in the destination.` } };
  }
  if (outcome === "completed") {
    return { ...prepared, state: "completed", execution: "completed",
      result: { schemaVersion: 1, receipt: observed.receipt, workspace: observed.projectionContext.workspace } };
  }
  return { ...prepared, ok: false, state: "unconfirmed", execution: "unconfirmed", error: withOwnLoginGuidance(failure) };
}

/** The backend previews and journals the move. This adapter carries the exact
 * reviewed plan on retry; neither run provenance nor pane state is rewritten. */
export async function collectAgentProjectMove({ agentId, projectId, projectSelector = projectId, movePlan, confirmRestart,
  backend, requestBackend }) {
  // `projectSelector` is the word text gives the project (project-selector.mjs).
  const base = { agentId, projectId, projectSelector, execution: "not_requested" };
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
      const reason = cannotMoveReason(failure, { ...base, backend });
      const continuation = afterCannotMove(failure, base, backend);
      return { ...base, ok: false, state: "refused", ...(continuation.switchToChat ? { continuation } : {}),
        error: reason ? { ...failure, message: reason }
          : withOwnLoginGuidance(withSourceBusyGuidance(failure, undefined, undefined, "retry", NOTHING_MOVED),
            NOTHING_MOVED) };
    }
    const refused = refusedApply(failure, prepared.plan.source);
    if (!refused) return checkedApply(prepared, failure, { backend, requestBackend });
    return { ...prepared, ok: false, state: "refused", execution: "refused", error: refused,
      continuation: { preview: previewAgain(prepared, backend) } };
  }
}

/** What to run next: after an answer that ended the plan or named why the
 * move can't be made, a new preview; after another refusal that changed
 * nothing, the same plan, unless its login stays old; while the move is under
 * way, nothing; while the outcome may be unknown, the exact plan. */
function nextSteps(report, reference) {
  const { continuation } = report;
  // The Agent as the person selects it again, and its project as text names it.
  // The switch takes only a whole Agent ID.
  if (continuation.preview) return [
    ...(continuation.switchToChat
      ? [`Switch to Chat: ${dureCommandLine(continuation.switchToChat.filter((word) => word !== "--json"))}`] : []),
    `Preview again: ${runCommandLine(reference, "move", "--project", report.projectSelector)}`];
  if (report.state === "refused") {
    return ownLoginComesBack(report.error) === false ? [] : [`Apply again: ${dureCommandLine(continuation.apply)}`];
  }
  if (report.state === "waiting") return [`Status: ${runCommandLine(reference, "show")}`, "Running the move again is not needed."];
  if (report.state === "repair_required") {
    return [`Resume in the source folder: ${runCommandLine(reference, "resume", "--confirm-restart")}`];
  }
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
    ...(move ? [`From: ${shortId(move.sourceWorkspace.projectId)} — ${move.sourceWorkspace.rootPath}`,
      `To: ${shortId(move.targetProject.projectId)} — ${move.targetWorkspace.rootPath}`,
      `Conversation: ${report.plan.providerConversationRef}`, "Project files are preserved. This restarts an idle or stopped provider in the destination folder. Original checkout claims remain retained."] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ${namedMessage(report.error.message ?? "Move refused", reference)}`] : []),
    ...(report.continuation && report.state !== "completed" ? nextSteps(report, reference) : []),
  ], reference).join("\n");
}
