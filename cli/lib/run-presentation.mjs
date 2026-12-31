import {
  AppControlClientError,
  appCapabilityFeature,
  publicAppControlIdentity,
  requestAppControl,
} from "./app-control-client.mjs";
import { backendHostLinksOrNone } from "./backend-host-links.mjs";
import { profileHostLink } from "./backend-profiles.mjs";
import { AGENT_SPAWN_SEND_DELIVERIES, agentSpawnLaunchProjection } from "./agent-spawn-query.mjs";
import { reportReceiptPermission } from "./spawn-permission.mjs";
import { folderTrustGuidance, openInApp, startupGateGuidance, stoppedAtStartupGate, watchedStartupGate } from "./run-startup-gate.mjs";
import { startWaitLines } from "./start-wait.mjs";
import { cloudStepGuidance } from "./cloud-steps.mjs";
import { runLoginGuidance } from "./spawn-credential-refusal.mjs";
import { validSpawnParent, validSpawnParentAgent } from "./contracts/spawn-parent.mjs";
export {
  resolveClientSpaceTarget as resolveRunPresentationTarget,
  resolveRunSpaceTarget,
} from "./space-selection.mjs";
import { parseAgentRuntimeInspectionEnvelope, sameAgentExecutionProfile } from "./contracts/agent-runtime.mjs";
import { validProjectPath } from "./project-contract.mjs";
import { GENERATION_FIELDS } from "./session-runtime-projection.mjs";
import { checkoutRegistrationMatches } from "./contracts/agent-spawn-worktree.mjs";

const API_VERSION = "dure.run-presentation/v1";
const SAFE_TOKEN = /^[A-Za-z0-9._:+-]{1,512}$/;
const GENERATION_KEYS = GENERATION_FIELDS.map(([key]) => key);

class RunPresentationError extends Error {
  constructor(code, message, options = {}) {
    super(message, options);
    this.name = "RunPresentationError";
    this.code = code;
  }
}

function fail(code, message) {
  throw new RunPresentationError(code, message);
}

/** Feature of the `agent.run_background_v1` contract: the presentation of an
 * SSH backend's Run or Agent may carry `appHostId` (#2245). */
export const APP_HOST_TARGET_FEATURE = "app_host_target_v1";

/** The app SSH Host `profile` is linked to, for an app that reads it: which
 * of its Hosts at the backend's address shows the Run. An older app rejects
 * unknown request keys and finds the Host by the address. */
function presentedAppHost({ profile, descriptor, loadLinks = backendHostLinksOrNone }) {
  if (!appCapabilityFeature(descriptor, RUN_BACKGROUND_CAPABILITY, APP_HOST_TARGET_FEATURE)) return {};
  const appHostId = profileHostLink(profile, (id) => loadLinks().get(id))?.hostId;
  return appHostId === undefined ? {} : { appHostId };
}

/** Where a Run's backend is, as a presentation request names it: `hostId` is
 * the profile's ID, `appHostId` the app's own Host. */
function runtimeSource(destination) {
  const { profile } = destination;
  if (!SAFE_TOKEN.test(profile?.id ?? "")) {
    fail(
      "client_backend_target_invalid",
      "Could not connect the selected backend to the Dure client.",
    );
  }
  if (profile?.transport?.kind === "local") {
    return { source: "local", hostId: "local" };
  }
  if (profile?.transport?.kind === "ssh") {
    const host = profile.transport.host;
    const user = profile.transport.user;
    const port = profile.transport.port;
    if (
      !SAFE_TOKEN.test(profile.id ?? "") ||
      typeof host !== "string" ||
      !host ||
      typeof user !== "string" ||
      !user ||
      !Number.isInteger(port)
    ) {
      fail(
        "client_backend_target_invalid",
        "Could not connect the selected SSH backend to the Dure client.",
      );
    }
    return {
      source: "ssh",
      hostId: profile.id,
      ...presentedAppHost(destination),
      remote: { host, port, user },
    };
  }
  fail(
    "client_backend_target_invalid",
    "Could not connect the selected backend transport to the Dure client.",
  );
}

function presentableRunPlan(report) {
  const receipt = report?.receipt;
  const plan = receipt?.plan;
  const request = plan?.request;
  const workspaceEvidence = receipt?.completed?.find(
    (stage) => stage?.stage === "worktree",
  )?.evidence;
  const projection = agentSpawnLaunchProjection(plan, workspaceEvidence);
  const launch = projection?.launch;
  let workspace = projection?.workspace ?? null;
  if (workspace?.kind === "existing_checkout" &&
      !checkoutRegistrationMatches(request.worktree, receipt?.checkoutRegistration)) workspace = null;
  if (workspace?.kind === "dedicated") {
    const rootPath = receipt?.checkoutRegistration?.instance?.canonicalPath;
    if (validProjectPath(rootPath)) workspace = { ...workspace, rootPath };
    else if (request.worktree.checkout_path !== undefined) workspace = null;
  }
  if (
    report?.kind !== "dure.agent_spawn.apply" ||
    !SAFE_TOKEN.test(receipt.operationId ?? "") ||
    !SAFE_TOKEN.test(plan?.agentId ?? "") ||
    !SAFE_TOKEN.test(plan?.workspaceId ?? "") ||
    !SAFE_TOKEN.test(plan?.authority?.projectId ?? "") ||
    !SAFE_TOKEN.test(request?.agentName ?? "") ||
    !SAFE_TOKEN.test(request?.providerId ?? "") ||
    !["native_cli", "structured_protocol"].includes(
      launch?.interactionProfile,
    ) ||
    workspace === null ||
    !["default", "auto_edit", "plan", "skip_permissions"].includes(
      request?.permissionMode,
    )
  ) {
    fail(
      "client_run_receipt_invalid",
      "Could not verify the exact runtime identity of the Run.",
    );
  }
  if (launch.interactionProfile === "native_cli") {
    const runtimeEvidence = receipt.completed.find(
      (stage) => stage?.stage === "runtime_launch",
    )?.evidence;
    const runtimeGeneration = runtimeEvidence?.session;
    const preparedLaunchIdempotencyKey = `spawn-runtime:${receipt.operationId}`;
    const launchIdempotencyKey = runtimeEvidence?.launch_idempotency_key ??
      (runtimeGeneration?.sessionId === launch.sessionId
        ? preparedLaunchIdempotencyKey
        : null);
    if (
      !SAFE_TOKEN.test(launch.sessionId ?? "") ||
      !SAFE_TOKEN.test(launchIdempotencyKey ?? "") ||
      (runtimeGeneration?.sessionId === launch.sessionId) !==
        (launchIdempotencyKey === preparedLaunchIdempotencyKey) ||
      runtimeGeneration?.workspaceId !== plan.workspaceId ||
      runtimeGeneration?.providerId !== request.providerId ||
      GENERATION_KEYS.some((key) => !SAFE_TOKEN.test(runtimeGeneration?.[key] ?? ""))
    ) {
      fail(
        "client_run_receipt_invalid",
        "Could not verify the exact runtime identity of the Run.",
      );
    }
    // A Run started on an existing conversation (runs resume --conversation)
    // names it, so the app records which conversation the Agent runs. A fork
    // names only its own, never its source.
    const providerConversationRef = request.providerConversationFork?.conversationRef ?? request.providerConversationRef;
    return {
      interactionProfile: "native_cli",
      receipt,
      plan,
      request,
      launch,
      launchIdempotencyKey,
      runtimeGeneration,
      workspace,
      ...(providerConversationRef ? { providerConversationRef } : {}),
    };
  }
  const binding = receipt.completed.find(
    (stage) => stage?.stage === "structured_launch",
  )?.evidence?.binding;
  if (
    launch.interactionProfile !== "structured_protocol" ||
    !SAFE_TOKEN.test(binding?.interactionSessionId ?? "") ||
    binding?.agentId !== plan.agentId ||
    binding?.providerId !== request.providerId ||
    !sameAgentExecutionProfile(binding?.executionProfile, request.executionProfile) ||
    !SAFE_TOKEN.test(binding?.runtime?.runtimeGeneration ?? "") ||
    !SAFE_TOKEN.test(binding?.runtime?.providerEpoch ?? "")
  ) {
    fail(
      "client_run_receipt_invalid",
      "Could not verify the exact runtime identity of the Run.",
    );
  }
  return {
    interactionProfile: "structured_protocol",
    receipt,
    plan,
    request,
    launch,
    binding,
    workspace,
  };
}

/** The native runtime the backend selected for an agent now: its Hmux session,
 * runtime workspace and generation. Both ways of opening a terminal read it here. */
function currentNativeRuntime(current, agentId) {
  const source = current?.authority?.authority;
  const binding = source?.binding;
  const generation = Object.fromEntries(GENERATION_KEYS.map((key) => [key, source?.[key]]));
  const launchIdempotencyKey = current?.launchIdempotencyKey ?? undefined;
  if (binding?.agentId !== agentId || binding.runtimeKindId !== "runtime.hmux" ||
      ![binding.sessionId, source.runtimeWorkspaceId, current.providerId, ...Object.values(generation)]
        .every((value) => typeof value === "string" && SAFE_TOKEN.test(value)) ||
      (launchIdempotencyKey !== undefined && !SAFE_TOKEN.test(launchIdempotencyKey))) {
    fail("client_run_runtime_invalid", "The current native runtime binding is invalid.");
  }
  return { sessionId: binding.sessionId, workspaceId: source.runtimeWorkspaceId, generation, launchIdempotencyKey };
}

/** A retained spawn receipt locates the Run; current backend selection supplies
 * its runtime. Never attach the predecessor merely because its launch succeeded. */
export function currentRunPresentationPlan(report, inspection) {
  let projected = presentableRunPlan({ ...report, kind: "dure.agent_spawn.apply" });
  const current = inspection?.receipt;
  const context = inspection?.projectionContext;
  if (context?.workspaceMove !== undefined) {
    // The parse checks that the move's source, terminal or Chat, is this agent.
    if (!parseAgentRuntimeInspectionEnvelope(inspection, projected.plan.agentId) ||
        current?.selectionRevision < context.workspaceMove.committedSelectionRevision ||
        context.agent.providerId !== projected.request.providerId ||
        !validProjectPath(context.workspace.rootPath)) {
      fail("client_run_runtime_invalid", "The committed project move could not be verified.");
    }
    // The retained receipt remains provenance. This action uses the shared
    // backend projection's committed workspace, never a client project override.
    projected = { ...projected, plan: { ...projected.plan,
      workspaceId: context.workspace.workspaceId,
      authority: { ...projected.plan.authority, projectId: context.project.projectId } },
      workspace: { kind: "project_root" } };
  }
  if (inspection?.state !== "stable" || current?.agentId !== projected.plan.agentId ||
      current.providerId !== projected.request.providerId ||
      context?.agent?.agentId !== projected.plan.agentId ||
      context.agent.workspaceId !== projected.plan.workspaceId ||
      context.workspace?.projectId !== projected.plan.authority.projectId ||
      (projected.workspace.rootPath !== undefined && context.workspace?.rootPath !== projected.workspace.rootPath) ||
      !validProjectPath(context.project?.rootPath)) {
    fail("client_run_runtime_unavailable", "Inspect this Run's current runtime before opening it.");
  }
  // It opens as the kind, account and permission mode it has now (#2905).
  const selected = current.authority;
  const request = { ...projected.request, executionProfile: current.executionProfile,
    permissionMode: current.permissionMode };
  if (selected?.interactionProfile === "structured_protocol") {
    const binding = selected.binding;
    if (binding?.agentId !== current.agentId || binding?.providerId !== current.providerId ||
        !SAFE_TOKEN.test(binding?.interactionSessionId ?? "")) {
      fail("client_run_runtime_invalid", "The current conversation binding is invalid.");
    }
    return { ...projected, interactionProfile: selected.interactionProfile, request, binding };
  }
  const { sessionId, workspaceId, generation, launchIdempotencyKey: currentKey } =
    currentNativeRuntime(current, current.agentId);
  const launchIdempotencyKey = currentKey ??
    (sessionId === projected.runtimeGeneration?.sessionId ? projected.launchIdempotencyKey : undefined);
  if (workspaceId !== projected.plan.workspaceId || !SAFE_TOKEN.test(launchIdempotencyKey ?? "")) {
    fail("client_run_runtime_invalid", "The current native runtime binding is invalid.");
  }
  const runtimeGeneration = { sessionId, workspaceId, providerId: current.providerId, ...generation };
  return { ...projected, interactionProfile: "native_cli", request, runtimeGeneration, launchIdempotencyKey,
    providerConversationRef: current.providerConversationRef ?? null };
}

export function hasPresentableAgentRuntime(report) {
  try {
    presentableRunPlan(report);
    return true;
  } catch {
    return false;
  }
}

/**
 * The compact head of a `dure run --json` receipt: the identities the next
 * command needs, read once from the verified receipt instead of being dug
 * out of `receipt.plan`, `receipt.completed[]` and `presentation.pane` by
 * every consumer. Keys are always present; a value the receipt cannot
 * vouch for is `null`, never guessed. `sessionId` is the launched native
 * Hmux session, so it is `null` for a structured-protocol Run, which has
 * no PTY session — `interactionProfile` says which case this is.
 * `startupGate` names the first-run gate an unfinished Run is stopped at,
 * so a `prompt_delivery_uncertain` head says why the prompt is undelivered, or
 * the one its agent's start was seen to wait on (`startWait`).
 */
export function runReceiptSummary(report, presentation = null) {
  const receipt = report?.receipt ?? null;
  const plan = receipt?.plan ?? null;
  const token = (value) => (typeof value === "string" && SAFE_TOKEN.test(value) ? value : null);
  let sessionId = null;
  let interactionProfile = null;
  try {
    const projected = presentableRunPlan(report);
    interactionProfile = projected.interactionProfile;
    if (projected.interactionProfile === "native_cli") {
      sessionId = token(projected.runtimeGeneration.sessionId);
    }
  } catch {
    // Not a verified succeeded receipt (a preview, an unfinished apply, a
    // failed stage): fall back to what the plan itself declares.
    const launch = plan?.launch ?? (plan?.sessionId !== undefined ? { interactionProfile: "native_cli", sessionId: plan.sessionId } : null);
    interactionProfile = ["native_cli", "structured_protocol"].includes(launch?.interactionProfile) ? launch.interactionProfile : null;
    sessionId = interactionProfile === "native_cli" ? token(launch?.sessionId) : null;
  }
  const permission = reportReceiptPermission(report);
  return {
    agentId: token(plan?.agentId),
    sessionId,
    workspaceId: token(plan?.workspaceId),
    panelId: token(presentation?.pane?.panelId),
    spaceId: token(presentation?.pane?.spaceId),
    state: token(receipt?.state),
    presentation: token(presentation?.state),
    interactionProfile,
    permissionMode: permission?.mode ?? null,
    permissionOrigin: permission?.origin ?? null,
    parent: validSpawnParent(plan?.request?.parent) ? plan.request.parent : null,
    parentAgent: validSpawnParentAgent(plan?.request?.parentAgent) ? plan.request.parentAgent : null,
    sendDelivery: AGENT_SPAWN_SEND_DELIVERIES.includes(plan?.request?.sendDelivery) ? plan.request.sendDelivery : null,
    ...(plan?.request?.worktree?.kind === "cloud" && plan.request.providerId === "claude" && receipt?.state === "succeeded"
      ? { cloud: { provider: "claude", delivery: "sent", stop: "Open Claude to stop this cloud session.", read: `dure read ${plan.agentId} --json` } }
      : {}),
    ...(plan?.request?.worktree?.kind === "cloud" && plan.request.providerId === "antigravity" && receipt?.state === "succeeded"
      ? { cloud: { provider: "antigravity", delivery: "sent", read: `dure read ${plan.agentId} --json` } }
      : {}),
    startupGate: stoppedAtStartupGate(receipt) ?? watchedStartupGate(report?.startWait),
    error: runReceiptError(report, token, presentation),
  };
}

/** What to do about a Run that stopped short, where the CLI knows: a Codex
 * login it can't use, a cloud's missing step, or a first-run question only a
 * person answers. */
export const runReceiptGuidance = (report, presentation = null) =>
  runLoginGuidance(report) ?? cloudStepGuidance(report) ?? folderTrustGuidance(report) ?? startupGateGuidance(report, presentation);

/** Why a Run stopped short, from the receipt's recovery or terminal code:
 *  the stage that failed, its machine code, the bounded detail line, and what
 *  to do about it where the CLI knows (`message`). */
function runReceiptError(report, token, presentation) {
  const receipt = report?.receipt;
  const recovery = receipt?.recovery;
  const code = token(recovery?.error_code) ?? token(receipt?.terminalCode);
  if (code === null) return null;
  const detail = recovery?.error_code === code && typeof recovery.error_detail === "string"
    ? recovery.error_detail
    : null;
  // Text receipts already print the observed wait. Include its commands in the JSON summary too.
  const guidance = runReceiptGuidance(report, presentation);
  const wait = startWaitLines(report.startWait, report.source?.profileId);
  return { stage: token(recovery?.stage ?? recovery?.inputs?.stage), code, detail,
    message: wait.length ? [...wait, guidance].filter(Boolean).join("\n") : guidance };
}

/** App capability: presentation requests may carry the Run's `parent`, the
 * Session it was started from, so the app can group a lead's workers. */
export const RUN_PARENT_PRESENTATION_CAPABILITY = "agent.run_parent_v1";

function appPresentsRunParent(descriptor) {
  return descriptor?.capabilities?.includes(RUN_PARENT_PRESENTATION_CAPABILITY) === true;
}

/** App capability: a presentation request's `parent` may also be the Agent
 * that started the Run (`{ agentId }`), a Chat agent with no Session. */
export const RUN_PARENT_AGENT_PRESENTATION_CAPABILITY = "agent.run_parent_agent_v1";

/** The receipt's parent, for an app that accepts it: the parent Agent where
 * the app reads one (including a local parent recorded on this computer for a
 * remote Run), else the parent Session. An older app rejects unknown request
 * keys and shapes, so it gets only what it declares. */
function presentedParent(request, descriptor, localParent) {
  if (descriptor?.capabilities?.includes(RUN_PARENT_AGENT_PRESENTATION_CAPABILITY) === true) {
    if (validSpawnParentAgent(request?.parentAgent)) {
      return { parent: { agentId: request.parentAgent.agentId } };
    }
    if (validSpawnParentAgent(localParent)) {
      return { parent: { agentId: localParent.agentId } };
    }
  }
  return appPresentsRunParent(descriptor) && validSpawnParent(request?.parent)
    ? { parent: { sessionId: request.parent.sessionId, workspaceId: request.parent.workspaceId } }
    : {};
}

/** App capability: presentation requests may carry `startedAtMs`, when the
 * Run's spawn operation started, so the app commits a lead's concurrent
 * workers in start order. */
export const RUN_START_ORDER_PRESENTATION_CAPABILITY = "agent.run_start_order_v1";

/** The receipt's start time, for an app that accepts it. */
function presentedStartOrder(receipt, descriptor) {
  return descriptor?.capabilities?.includes(RUN_START_ORDER_PRESENTATION_CAPABILITY) === true &&
    Number.isSafeInteger(receipt?.createdAtMs) && receipt.createdAtMs >= 0
    ? { startedAtMs: receipt.createdAtMs }
    : {};
}

/** App capability: the app adopts Runs without showing a pane. */
export const RUN_BACKGROUND_CAPABILITY = "agent.run_background_v1";

/** Feature of the `agent.run_background_v1` contract: a pane presentation may
 * carry `workerColumnFloor: true`, and a new worker whose lead's column has
 * no readable cell left then continues without a pane; the app answers with
 * the registered Agent and `reason: "worker_column_full"` (#1304). */
export const WORKER_COLUMN_FLOOR_FEATURE = "worker_column_floor_v1";
const WORKER_COLUMN_FULL_REASON = "worker_column_full";

/** The floor, for a pane presentation that asked for it and an app that
 * reads it. An older app rejects unknown request keys, and an explicit open
 * never asks, so either keeps getting a cell. */
function presentedWorkerColumnFloor(target, workerColumnFloor, descriptor) {
  return target.state === "requested" && workerColumnFloor === true &&
    appCapabilityFeature(descriptor, RUN_BACKGROUND_CAPABILITY, WORKER_COLUMN_FLOOR_FEATURE)
    ? { workerColumnFloor: true }
    : {};
}

function managedRunPresentationRequestFromPlan(projected, destination) {
  const { target, profile, projectPath, descriptor, localParent, workerColumnFloor } = destination;
  if (target?.state !== "requested" && target?.state !== "background") {
    fail("client_space_target_invalid", "A Space is required to open the pane.");
  }
  const {
    receipt,
    plan,
    request,
    launch,
    launchIdempotencyKey,
    runtimeGeneration,
    workspace,
  } = projected;
  const runtime = runtimeSource(destination);
  const isPreparedRuntime =
    runtimeGeneration.sessionId === launch.sessionId &&
    launchIdempotencyKey === `spawn-runtime:${receipt.operationId}`;
  return {
    schemaVersion: 1,
    runtime: "hmux_managed_v1",
    ...runtime,
    backendProfileId: profile.id,
    operationId: receipt.operationId,
    agentId: plan.agentId,
    agentName: request.agentName,
    projectId: plan.authority.projectId,
    providerId: request.providerId,
    executionProfile: request.executionProfile,
    ...(projected.providerConversationRef === undefined ? {} : { providerConversationRef: projected.providerConversationRef }),
    sessionId: runtimeGeneration.sessionId,
    ...(isPreparedRuntime
      ? {}
      : {
          preparedSessionId: launch.sessionId,
          launchIdempotencyKey,
        }),
    workspaceId: plan.workspaceId,
    worktree: workspace,
    generation: Object.fromEntries(GENERATION_KEYS.map((key) => [key, runtimeGeneration[key]])),
    permissionMode: request.permissionMode,
    ...(target.state === "background" ? {} : { spaceId: target.spaceId, windowLabel: target.windowLabel }),
    ...(target.referencePanelId
      ? { referencePanelId: target.referencePanelId }
      : {}),
    ...(projectPath ? { projectPath } : {}),
    ...presentedParent(request, descriptor, localParent),
    ...presentedStartOrder(receipt, descriptor),
    ...presentedWorkerColumnFloor(target, workerColumnFloor, descriptor),
  };
}

function structuredRunPresentationRequestFromPlan(projected, destination) {
  const { target, profile, projectPath, descriptor, localParent, workerColumnFloor } = destination;
  if (target?.state !== "requested" && target?.state !== "background") {
    fail("client_space_target_invalid", "A Space is required to open the pane.");
  }
  const { receipt, plan, request, binding, workspace } = projected;
  const runtime = runtimeSource(destination);
  return {
    schemaVersion: 1,
    interactionProfile: "structured_protocol",
    backendProfileId: profile.id,
    ...runtime,
    backend: {
      id: plan.authority.backendId,
      generation: plan.authority.backendGeneration,
    },
    operationId: receipt.operationId,
    agentId: plan.agentId,
    agentName: request.agentName,
    projectId: plan.authority.projectId,
    providerId: request.providerId,
    executionProfile: request.executionProfile,
    interactionSessionId: binding.interactionSessionId,
    workspaceId: plan.workspaceId,
    worktree: workspace,
    permissionMode: request.permissionMode,
    ...(target.state === "background" ? { presentation: "background" } : { spaceId: target.spaceId }),
    windowLabel: target.windowLabel,
    ...(target.referencePanelId
      ? { referencePanelId: target.referencePanelId }
      : {}),
    ...(projectPath ? { projectPath } : {}),
    ...presentedParent(request, descriptor, localParent),
    ...presentedStartOrder(receipt, descriptor),
    ...presentedWorkerColumnFloor(target, workerColumnFloor, descriptor),
  };
}

/** The app request that presents a Run: a structured Run's conversation, or
 * a native Run's exact Hmux runtime. */
export function runPresentationRequest({ report, currentRuntime, ...destination }) {
  const projected = currentRuntime
    ? currentRunPresentationPlan(report, currentRuntime)
    : presentableRunPlan(report);
  return projected.interactionProfile === "structured_protocol"
    ? structuredRunPresentationRequestFromPlan(projected, destination)
    : managedRunPresentationRequestFromPlan(projected, destination);
}

/** App capability: `/hmux/attach` places a native Agent's current runtime
 * without a Run record (an Agent the app launched, resumed or imported). */
export const AGENT_RUNTIME_PRESENTATION_CAPABILITY = "hmux.attach.agent_runtime_v1";

export function appPresentsAgentRuntime(descriptor) {
  return descriptor?.capabilities?.includes(AGENT_RUNTIME_PRESENTATION_CAPABILITY) === true;
}

/** Build the receipt-free presentation of an Agent's current native runtime.
 * The backend's runtime projection is the only identity source; the app
 * re-verifies the live Hmux generation and never launches a provider. */
export function agentRuntimePresentationRequest({ agent, currentRuntime, ...destination }) {
  const { target, profile } = destination;
  if (target?.state !== "requested") {
    fail("client_space_target_invalid", "A Space is required to open the pane.");
  }
  const current = currentRuntime?.receipt;
  const context = currentRuntime?.projectionContext;
  const selected = current?.authority;
  if (currentRuntime?.state !== "stable" || !SAFE_TOKEN.test(agent?.agentId ?? "") ||
      current?.agentId !== agent.agentId || context?.agent?.agentId !== agent.agentId ||
      context.agent.providerId !== current.providerId || !SAFE_TOKEN.test(current.providerId ?? "") ||
      !SAFE_TOKEN.test(context.project?.projectId ?? "") ||
      !validProjectPath(context.project?.rootPath) || !validProjectPath(context.workspace?.rootPath)) {
    fail("client_run_runtime_unavailable", "Inspect this Agent's current runtime before opening it.");
  }
  if (selected?.interactionProfile !== "native_cli") {
    fail("agent_runtime_presentation_unsupported",
      "Only Terminal Agents without a Run record can be opened from the CLI. Open this Chat Agent from the app.");
  }
  const { sessionId, workspaceId, generation, launchIdempotencyKey } = currentNativeRuntime(current, agent.agentId);
  if (!["default", "auto_edit", "plan", "skip_permissions"].includes(current.permissionMode)) {
    fail("client_run_runtime_invalid", "The current native runtime binding is invalid.");
  }
  const workspaceRoot = context.workspace.rootPath;
  return {
    schemaVersion: 1,
    runtime: "hmux_managed_v1",
    identity: "agent_runtime",
    ...runtimeSource(destination),
    backendProfileId: profile.id,
    agentId: agent.agentId,
    // The backend keeps no display name; the Agent ID is a unique fallback.
    agentName: SAFE_TOKEN.test(agent.name ?? "") ? agent.name : agent.agentId,
    projectId: context.project.projectId,
    projectPath: context.project.rootPath,
    providerId: current.providerId,
    executionProfile: current.executionProfile,
    providerConversationRef: current.providerConversationRef ?? null,
    sessionId,
    ...(launchIdempotencyKey === undefined ? {} : { launchIdempotencyKey }),
    workspaceId,
    workspaceRootPath: workspaceRoot,
    generation,
    permissionMode: current.permissionMode,
    spaceId: target.spaceId,
    windowLabel: target.windowLabel,
    ...(target.referencePanelId ? { referencePanelId: target.referencePanelId } : {}),
  };
}

/** Place an Agent's current native runtime in a pane through an app that
 * advertises the receipt-free contract. Callers check the capability first. */
export async function presentAgentRuntime({ agent, currentRuntime, target, profile, descriptor,
  loadLinks, fetchImpl } = {}) {
  if (target?.state === "headless") {
    return { schemaVersion: 1, apiVersion: API_VERSION, state: "headless", reason: target.reason };
  }
  const body = agentRuntimePresentationRequest({ agent, currentRuntime, target, profile, descriptor, loadLinks });
  const payload = await requestAppControl({ descriptor, path: "/hmux/attach", body, fetchImpl });
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    state: "opened",
    reason: target.reason,
    client: publicAppControlIdentity(descriptor),
    pane: publicPane(payload, body),
  };
}

function publicPane(payload, expected) {
  const pane = payload?.pane;
  const projectedSpaceId = pane?.spaceId;
  const legacySpaceId = pane?.desktopId;
  const spaceId = projectedSpaceId ?? legacySpaceId;
  const commonInvalid =
    !pane ||
    typeof pane !== "object" ||
    !SAFE_TOKEN.test(spaceId ?? "") ||
    !SAFE_TOKEN.test(pane.panelId ?? "") ||
    !SAFE_TOKEN.test(pane.agentId ?? "") ||
    !["created", "reused"].includes(pane.outcome) ||
    (projectedSpaceId !== undefined &&
      legacySpaceId !== undefined &&
      projectedSpaceId !== legacySpaceId) ||
    spaceId !== expected.spaceId ||
    pane.agentId !== expected.agentId;
  const structured = expected.interactionProfile === "structured_protocol";
  const profileInvalid = structured
    ? !SAFE_TOKEN.test(pane?.interactionSessionId ?? "") ||
      pane?.interactionProfile !== "structured_protocol" ||
      pane?.interactionSessionId !== expected.interactionSessionId
    : !SAFE_TOKEN.test(pane?.sessionId ?? "") ||
      !SAFE_TOKEN.test(pane?.workspaceId ?? "") ||
      pane?.runtime !== "hmux_managed_v1" ||
      pane?.sessionId !== expected.sessionId ||
      pane?.workspaceId !== expected.workspaceId;
  if (commonInvalid || profileInvalid) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure client Agent pane receipt is invalid.",
    );
  }
  if (structured) {
    return {
      spaceId,
      panelId: pane.panelId,
      agentId: pane.agentId,
      interactionSessionId: pane.interactionSessionId,
      interactionProfile: pane.interactionProfile,
      outcome: pane.outcome,
    };
  }
  return {
    spaceId,
    panelId: pane.panelId,
    agentId: pane.agentId,
    sessionId: pane.sessionId,
    workspaceId: pane.workspaceId,
    runtime: pane.runtime,
    outcome: pane.outcome,
  };
}

/** Whether a connected app adopts local Runs on this backend without showing a pane. */
export function appAdoptsBackgroundRuns(descriptor, profile) {
  return descriptor?.capabilities?.includes(RUN_BACKGROUND_CAPABILITY) === true && profile?.transport?.kind === "local";
}

/** Register a started Run, terminal or chat, so the app lists it without a
 * pane, also when no pane opens for it (#2905, #5008). Local Runs always
 * register; SSH Runs register only when `adoptRemote` is true (headless
 * `dure run`), avoiding a duplicate SSH round-trip ahead of explicit pane
 * presentation and leaving conversation resume local-only. A terminal Run
 * joins the existing durable Agent recovery lifecycle; a chat Run is
 * presented in the background. The Run has started either way: a registration
 * the app refused is reported, never thrown. */
export async function registerAgentRunInBackground({
  report, profile, projectPath, descriptor, adoptRemote = false, localParent, loadLinks, fetchImpl,
}) {
  const adopts = appAdoptsBackgroundRuns(descriptor, profile) ||
    (adoptRemote && profile?.transport?.kind === "ssh" &&
      descriptor?.capabilities?.includes(RUN_BACKGROUND_CAPABILITY) === true);
  if (!adopts) return undefined;
  try {
    const projected = presentableRunPlan(report);
    if (projected.interactionProfile === "structured_protocol") {
      const { agent } = await presentAgentRunRuntime({
        report, target: { state: "background", windowLabel: "main" },
        profile, projectPath, descriptor, localParent, loadLinks, fetchImpl,
      });
      return { state: "registered", agentId: agent.agentId, interactionSessionId: agent.interactionSessionId };
    }
    const body = managedRunPresentationRequestFromPlan(projected, {
      target: { state: "background" }, profile, projectPath, descriptor, localParent, loadLinks,
    });
    const payload = await requestAppControl({ descriptor, path: "/agent/run-background", body, fetchImpl });
    if (payload?.agent?.agentId !== body.agentId || payload.agent.sessionId !== body.sessionId) {
      fail("client_response_invalid", "The client did not register the exact Run.");
    }
    return { state: "registered", agentId: body.agentId, sessionId: body.sessionId };
  } catch (error) {
    return { state: "failed", error: { code: error?.code ?? "run_background_registration_failed" } };
  }
}

/** Whether the app answered a pane presentation that asked for the worker
 * column floor with no pane: the worker continues without one. */
function unplacedAnswer(payload, body) {
  return body.workerColumnFloor === true && payload?.pane === undefined &&
    payload?.reason === WORKER_COLUMN_FULL_REASON;
}

/** Present a Run in the app. `workerColumnFloor` is `dure run`'s ask that a
 * new worker take only a readable cell of its lead's column; an explicit
 * open omits it and always gets a cell. */
export async function presentAgentRunRuntime({
  report,
  currentRuntime,
  target,
  profile,
  projectPath,
  descriptor,
  localParent,
  workerColumnFloor,
  loadLinks,
  fetchImpl,
} = {}) {
  if (target?.state === "headless") {
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      state: "headless",
      reason: target.reason,
    };
  }
  const body = runPresentationRequest({
    report,
    currentRuntime,
    target,
    profile,
    projectPath,
    descriptor,
    localParent,
    workerColumnFloor,
    loadLinks,
  });
  const structured = body.interactionProfile === "structured_protocol";
  const payload = await requestAppControl({
    descriptor,
    path: structured ? "/agent/present" : "/hmux/attach",
    body,
    fetchImpl,
  });
  const unplaced = unplacedAnswer(payload, body);
  if (target.state === "background" || unplaced) {
    const runtimeKey = structured ? "interactionSessionId" : "sessionId";
    if (payload?.agent?.agentId !== body.agentId || payload.agent[runtimeKey] !== body[runtimeKey]) {
      fail("client_response_invalid", "The client did not register the requested Run.");
    }
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      state: "background",
      ...(unplaced ? { reason: WORKER_COLUMN_FULL_REASON } : {}),
      client: publicAppControlIdentity(descriptor),
      agent: payload.agent,
    };
  }
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    state: "opened",
    reason: target.reason,
    client: publicAppControlIdentity(descriptor),
    pane: publicPane(payload, body),
  };
}

/** What `dure run` reports when the pane of the started Run in `report` did
 * not open in `target`: why, and the command that opens it. */
export function failedRunPresentation(error, { report, target }) {
  const requested = target.state === "requested";
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    state: requested ? "failed" : "headless",
    reason: requested ? "client_request_failed" : "source_pane_unavailable",
    ...(requested
      ? {
          error: {
            code:
              typeof error?.code === "string"
                ? error.code
                : "client_presentation_failed",
            message: `Open its pane with ${openInApp({
              agentId: report.receipt.plan.agentId,
              backendProfileId: report.source?.profileId,
              spaceId: target.spaceId,
            })}.`,
          },
        }
      : {}),
  };
}

/** `dure run` exits 3 when the Run started but its pane did not open. */
export const RUN_PANE_FAILED_EXIT_CODE = 3;

/**
 * The `dure run` exit status once the Run has a presentable runtime. The
 * Run's own outcome comes first (0 succeeded, 1 its receipt did not, 4 it waits
 * at its start). A pane
 * that failed to open after a succeeded Run exits 3, never 2: exit 2 means
 * nothing started, and a caller that retries on it must not start a second
 * agent beside the one already working.
 */
export function runCommandExitCode(runExitCode, presentation) {
  if (runExitCode !== 0) return runExitCode;
  return presentation?.state === "failed" ? RUN_PANE_FAILED_EXIT_CODE : 0;
}

export function formatRunPresentation(presentation) {
  if (presentation.state === "opened") {
    return `pane\t${presentation.pane.spaceId}/${presentation.pane.panelId}`;
  }
  if (presentation.state === "failed") {
    return `pane\tfailed (${presentation.error.code}); the Run continues headlessly. ${presentation.error.message}`;
  }
  if (presentation.state === "background" && presentation.reason) {
    return `pane\tbackground (${presentation.reason}); the Run continues without a pane. ` +
      `dure runs open ${presentation.agent?.agentId ?? "AGENT"} --space ID gives it one.`;
  }
  return "pane\theadless";
}
