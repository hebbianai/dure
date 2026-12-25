import { quoteArgument } from "../dure-command-line.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";

/** The backend owns admission. Desktop and CLI carry the same reviewed plan,
 * including an immutable idle observation when the source is live. */
export function isAgentProjectMovePlan(plan, agentId, projectId) {
  const move = plan?.workspaceMove;
  const policy = plan?.sourceStopPolicy;
  const observed = policy?.preserve_observed;
  const profile = plan?.targetInteractionProfile;
  const sourceBinding = plan?.sourceAuthority?.binding;
  const sameMode = profile === "native_cli"
    ? plan.source?.interactionProfile === undefined || plan.source.interactionProfile === profile
    : profile === "structured_protocol" && plan.source?.interactionProfile === profile &&
      plan.sourceAuthority?.interactionProfile === profile &&
      isDureDomainIdV1(sourceBinding?.interactionSessionId) && sourceBinding.agentId === agentId &&
      sourceBinding.providerId === plan.source.providerId && sourceBinding.providerConversationRef === plan.providerConversationRef;
  const safeStop = policy === undefined || policy === "preserve" ||
    (observed && Number.isSafeInteger(observed.runtimeRevision) && observed.runtimeRevision > 0 &&
      Number.isSafeInteger(observed.observedThroughOutputSeq) && observed.observedThroughOutputSeq >= 0);
  return Boolean(safeStop && plan?.schemaVersion === 1 && plan.source?.agentId === agentId &&
    Number.isSafeInteger(plan.source.revision) && plan.source.revision > 0 &&
    isDureDomainIdV1(plan.operationId) && isDureDomainIdV1(plan.idempotencyKey) &&
    ["codex", "claude"].includes(plan.source.providerId) && sameMode &&
    typeof plan.providerConversationRef === "string" && plan.providerConversationRef.length > 0 &&
    move?.sourceAgent?.agentId === agentId &&
    isDureDomainIdV1(move.sourceWorkspace?.workspaceId) && isDureDomainIdV1(move.sourceWorkspace?.projectId) &&
    typeof move.sourceWorkspace?.rootPath === "string" && move.sourceWorkspace.rootPath.length > 0 &&
    move.targetProject?.projectId === projectId &&
    move.targetWorkspace?.projectId === projectId && isDureDomainIdV1(move.targetWorkspace.workspaceId) &&
    typeof move.targetWorkspace.rootPath === "string" && move.targetWorkspace.rootPath.length > 0);
}

export function isAgentProjectMoveReceipt(result, plan) {
  const receipt = result?.receipt;
  if (!(result?.schemaVersion === 1 && receipt?.agentId === plan.source.agentId &&
    receipt.providerId === plan.source.providerId && receipt.selectionRevision === plan.source.revision + 1 &&
    receipt.providerConversationRef === plan.providerConversationRef &&
    receipt.authority?.interactionProfile === plan.targetInteractionProfile)) return false;
  if (plan.targetInteractionProfile === "native_cli") {
    return receipt.authority.authority?.runtimeWorkspaceId === plan.workspaceMove.targetWorkspace.workspaceId;
  }
  // Structured bindings have no Hmux workspace ID. Require the committed
  // workspace and exact journal lineage, rather than trusting the requested cwd.
  const sourceSession = plan.sourceAuthority?.binding?.interactionSessionId;
  const binding = receipt.authority.binding;
  return plan.targetInteractionProfile === "structured_protocol" &&
    isDureDomainIdV1(sourceSession) && binding?.interactionSessionId === sourceSession &&
    binding.agentId === plan.source.agentId && binding.providerId === plan.source.providerId &&
    binding.providerConversationRef === plan.providerConversationRef &&
    receipt.transitionLineage?.operationId === plan.operationId && isMoveTarget(result.workspace, plan);
}

/** Whether `workspace` is the one the plan moves its Agent into. */
function isMoveTarget(workspace, plan) {
  const target = plan.workspaceMove.targetWorkspace;
  return workspace?.workspaceId === target.workspaceId && workspace.projectId === target.projectId &&
    workspace.rootPath === target.rootPath;
}

/** This plan's move as `agentRuntimeChangeOutcome` finds it in a read of the
 * Agent's runtime, for the CLI and the move dialog alike (#2662). It is done
 * when the read's receipt passes the same check as the apply's answer and the
 * Agent is in the destination workspace, which the apply also checks last
 * (`agent_project_move_target_workspace_mismatch`). The backend names that
 * workspace for the plan's operation (`move-<operationId>`), so another move
 * to the same project is not this one. */
export const agentProjectMoveChange = (plan) => ({
  sourceRevision: plan.source.revision,
  ours: (transition) => transition.operationId === plan.operationId,
  done: ({ receipt, projectionContext }) => isMoveTarget(projectionContext?.workspace, plan) &&
    isAgentProjectMoveReceipt({ schemaVersion: 1, receipt, workspace: projectionContext.workspace }, plan),
});

/** Answers to a move's apply that came before anything stopped and leave
 * only a new preview sure to move the agent: its source changed since the
 * preview, was busy, or was kept by the stop, whose answer ends the plan
 * (#2662). */
const PLAN_ENDED = new Set(["agent_project_move_preview_stale", "agent_runtime_source_busy",
  "agent_runtime_source_retained"]);
export const endsAgentProjectMovePlan = (code) => PLAN_ENDED.has(code);

/** Why the backend can't make a move, by its answer's code: the closed list
 * of causes a person can act on, which the CLI and the move dialog word
 * alike. Any other code has no cause to name (#2662). */
const MOVE_REFUSALS = new Map([
  ["agent_project_move_already_in_project", "already_there"],
  ["agent_project_move_project_not_registered", "project_not_registered"],
  ["agent_project_move_history_unavailable", "history_unavailable"],
  ["agent_project_move_structured_unsupported", "kind_unsupported"],
  // A Terminal agent of a provider without project moves (provider-adapter).
  ["conversation_project_move_unsupported", "kind_unsupported"],
  ["agent_project_move_provider_version_unsupported", "version_unsupported"],
  ["agent_project_move_provider_version_unavailable", "version_unchecked"],
  ["agent_project_move_background_session", "background_session"],
  ["agent_project_move_source_unavailable", "source_changing"],
]);
export const agentProjectMoveRefusal = (code) => MOVE_REFUSALS.get(code);
export const agentProjectMoveRefusalCodes = () => [...MOVE_REFUSALS.keys()];

/** What a move's refusal for a background session names for `claude stop`:
 * its ID and the account's own folder, each when it can stand in a command
 * line, and the name of the agent's folder, which tells its sessions apart
 * (#3893). */
export const moveBackgroundDetails = (details) => {
  const { backgroundSessionId: id, accountFolder: folder, agentFolder: name } = details ?? {};
  return {
    ...(typeof id === "string" && /^[A-Za-z0-9][A-Za-z0-9-]{0,63}$/.test(id) ? { backgroundSessionId: id } : {}),
    ...(typeof folder === "string" && /^\/[^\p{Cc}\u202a-\u202e\u2066-\u2069]{0,1023}$/u.test(folder)
      ? { accountFolder: folder } : {}),
    ...(typeof name === "string" && /^[^/\p{Cc}\u202a-\u202e\u2066-\u2069]{1,255}$/u.test(name) ? { agentFolder: name } : {}),
  };
};
/** The commands that end that session, as a shell reaches the account's
 * sessions with them: the one that stops it, or while its ID isn't known, the
 * list to find it in and the stop with a place for the ID. */
export const moveBackgroundCommands = (details) => {
  const { accountFolder, backgroundSessionId } = moveBackgroundDetails(details);
  const claude = accountFolder ? `CLAUDE_CONFIG_DIR=${quoteArgument(accountFolder)} claude` : "claude";
  return backgroundSessionId ? [`${claude} stop ${backgroundSessionId}`]
    : [`${claude} agents --json --all`, `${claude} stop <ID>`];
};

