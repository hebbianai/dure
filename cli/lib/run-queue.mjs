// Queueing new-agent starts for when computer and login room open (#4858).
// `dure run --when-room` enqueues; `dure runs queue` inspects, starts now,
// moves up, takes out and changes the concurrency limit.

import { privateFinding } from "./contracts/start-place.mjs";
import { createPreviewWait } from "./agent-spawn-preview.mjs";
import { WAKE_POLICY } from "./inbox-wake-policy.mjs";
import { sendDeliveryUnsupported } from "./send-delivery.mjs";
import { NOTICES_CAPABILITY } from "./agent-manager-choice.mjs";
import { approvalCapability, approvalRefusal } from "./permission-override.mjs";
import { AGENT_ORIGIN, AGENT_SPAWN_UNATTENDED_CAPABILITY, acceptsAgentOrigin, startRequest } from "./agent-start-query.mjs";
import { backendCapabilityUnsupported, backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim, nobodyAtTerminal } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { WORK_LEVEL, QUEUED_WORK_LEVEL, validLevelRequest } from "./contracts/work-level-launch.mjs";
import { PROVIDER_CHECKING, PROVIDER_CHOICE } from "./contracts/launch-provider.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { spawnParentRequestFields } from "./contracts/spawn-parent.mjs";
import { wholeProjectId } from "./project-selector.mjs";
import { hostName } from "./run-host-check.mjs";
import { worktreeBase } from "./run-place.mjs";
import { runPermissions } from "./run-usage.mjs";
import { limitResetTime } from "./usage-pace.mjs";

export const AGENT_SPAWN_QUEUE_CAPABILITY = "agent_spawn.queue.v1";
export const AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY = "agent_spawn.queue.memory_guard.v1";

const PROGRESS_CAPABILITY = "work_claim.progress.v1";

function providerLabel(id) {
  if (!id) return "-";
  if (id === "auto") return "Auto";
  return PROVIDERS[id]?.label ?? id;
}

/** Plain-English reason for CLI output (lower case after the colon). */
export function formatQueueWaitReason(reason, { queueId, host = "this computer", backendId } = {}) {
  if (!reason) return "starting now";
  switch (reason.kind) {
    case "computer_busy":
      if (reason.memoryCritical) return `waits for free memory on ${host}`;
      if (reason.loadCritical) return `waits until ${host} is less busy`;
      if (typeof reason.workingAgents === "number" && typeof reason.maxWorking === "number") {
        const id = typeof queueId === "string" && queueId.trim() ? queueId.trim() : "<id>";
        const backendFlag = backendId && backendId !== "local" ? ` --backend ${backendId}` : "";
        return `waits for room on ${host} (${reason.workingAgents} of ${reason.maxWorking} working): start it now with dure runs queue start ${id}${backendFlag}, or raise the limit with dure runs queue limit${backendFlag}`;
      }
      return `waits for room on ${host}`;
    case "usage_limit": {
      const target = reason.providerId
        ? reason.accountName
          ? `${providerLabel(reason.providerId)} (${reason.accountName})`
          : providerLabel(reason.providerId)
        : "an allowed login";
      return typeof reason.resetsAtMs === "number"
        ? `waits for ${target}, free again at ${limitResetTime(reason.resetsAtMs)}`
        : `waits for ${target}`;
    }
    case "sign_in_required": {
      const target = reason.providerId ? `${providerLabel(reason.providerId)} sign-in` : "sign-in";
      return `waits for ${target}`;
    }
    case "account_removed":
      return reason.accountName
        ? `account "${reason.accountName}" was removed`
        : "chosen account was removed";
    case "permission_removed":
      return "chosen permission is no longer allowed";
    case "model_unavailable":
      if (!reason.model && reason.providerId === "auto") return "no model matches the requested choices";
      return reason.model ? `model "${reason.model}" is no longer available` : "chosen model is no longer available";
    case "folder_unavailable":
      return reason.trustRequired ? "waits for folder trust" : "project folder is unavailable";
    case "start_blocked":
      if (reason.code === PROVIDER_CHECKING) return "waits while Dure checks accounts";
      return reason.code === "agent_start_queue_unreadable_row"
        ? "needs a newer Dure version"
        : `blocked (${reason.code ?? "start_failed"})`;
    default:
      return "waits for room";
  }
}

function queueRequest(backend, operation, body, { requestBackend, deadlineMs, extraCapabilities = [] } = {}) {
  const approval = approvalCapability(body.start?.providerId, body.start?.permissionOverride);
  return (requestBackend ?? performBackendProfileRequest)(backend.profile, {
    operation,
    requiredCapabilities: [
      AGENT_SPAWN_QUEUE_CAPABILITY,
      ...(body.start?.providerId === "auto" ? [PROVIDER_CHOICE] : []),
      ...(body.start?.workLevel ? [WORK_LEVEL, QUEUED_WORK_LEVEL] : []),
      ...(approval ? [approval] : []),
      ...(body.issue ? [PROGRESS_CAPABILITY] : []),
      ...(body.start?.notifyBatchMs === undefined ? [] : [WAKE_POLICY]),
      ...extraCapabilities,
    ],
    body: { schemaVersion: 1, ...body },
    ...(deadlineMs === undefined ? {} : { deadlineMs }),
  });
}

function restingAgentLabel(agent) {
  const name = typeof agent?.name === "string" ? agent.name.trim() : "";
  return name && name !== agent.agentId ? `${name} (${agent.agentId})` : agent.agentId;
}

function joinList(items) {
  if (items.length <= 1) return items[0] ?? "";
  if (items.length === 2) return `${items[0]} and ${items[1]}`;
  return `${items.slice(0, -1).join(", ")} and ${items.at(-1)}`;
}

/** Single-line status printed when an agent's start waits automatically for
 * free memory on the target computer (#4858 slice 4). */
export function formatMemoryWaitLine(
  { title, queueId, position, restingAgents = [] },
  { host = "this computer", backendId } = {},
) {
  const name = typeof title === "string" && title.trim() ? title.trim() : "This start";
  const pos = Number.isSafeInteger(position) && position > 0 ? position : 1;
  const base = `${name} waits for free memory on ${host}, #${pos} in line (${queueId}). It starts by itself.`;
  const resting = Array.isArray(restingAgents)
    ? restingAgents.filter((a) => typeof a?.agentId === "string" && a.agentId.length > 0).slice(0, 3)
    : [];
  if (resting.length === 0) return base;
  const first = resting[0];
  const removeCmd = backendId && backendId !== "local"
    ? `dure runs queue remove ${queueId} --backend ${backendId}`
    : `dure runs queue remove ${queueId}`;
  if (resting.length === 1) {
    return `${base} Your agent ${restingAgentLabel(first)} is resting here. To give it the work instead: \`dure send ${first.agentId} "<task>"\`, then \`${removeCmd}\`.`;
  }
  const labels = joinList(resting.map(restingAgentLabel));
  return `${base} Your agents ${labels} are resting here. To give one of them the work instead: \`dure send ${first.agentId} "<task>"\`, then \`${removeCmd}\`.`;
}

function unsupportedError(backend, verb) {
  if (!backend?.profile || backend.error) return backendRequestFailure(backend?.error, backend?.profile);
  return backendCapabilityUnsupported(backend, AGENT_SPAWN_QUEUE_CAPABILITY, verb);
}

function queueCatchError(error, profile) {
  if (isBackendRequestError(error) || !error?.code) {
    return backendRequestFailure(error, profile);
  }
  return {
    code: error.code,
    message: error.message,
    ...(typeof error.remoteCode === "string" ? { remoteCode: error.remoteCode } : {}),
    ...(error.waitReason ? { waitReason: error.waitReason } : {}),
    ...(error.details ? { details: error.details } : {}),
  };
}

function levelQueueProblem(backend, level, providerId, model) {
  if (level === undefined) return null;
  if (providerId !== "auto" || model !== undefined || !validLevelRequest(level)) {
    return { code: "agent_spawn_request_invalid", message: "Choose a valid kind of work or a model." };
  }
  return backendCapabilityUnsupported(backend, WORK_LEVEL, "start by kind of work") ??
    backendCapabilityUnsupported(backend, QUEUED_WORK_LEVEL, "queue a start by kind of work");
}

function autoQueueProblem(backend, executionProfile, worktree) {
  if (executionProfile !== undefined || worktree?.kind === "cloud") {
    return { code: "agent_spawn_request_invalid", message: "Choose a service to use a specific account or the cloud." };
  }
  return backendCapabilityUnsupported(backend, PROVIDER_CHOICE, "choose a service for this start");
}

/** Enqueues a `dure run --when-room` start on the target backend. */
export async function enqueueAgentRun({
  explicitName,
  issue,
  unattended: nobodyThere = nobodyAtTerminal(),
  appSelected = false,
  implicitProject = false,
  projectId,
  projectPath,
  providerId, workLevel,
  worktree = { kind: "project_root" },
  permissionOverride,
  model,
  effort,
  executionProfile,
  setupCommand,
  runtime,
  interactionPreference,
  chatFallback = false,
  parent,
  startedByAgent = false,
  sendDelivery,
  notifyBatchMs,
  notify,
  noRecovery = false,
  ephemeral = false,
  prompt,
  idempotencyKey,
  generatedKey = false,
  backend,
  deadlineMs,
  requestBackend,
  json = false,
  warn = (text) => process.stderr.write(text),
} = {}) {
  const base = { schemaVersion: 1, apiVersion: "dure.run-queue/v1", action: "enqueue" };
  const refusal = approvalRefusal(backend?.profile, providerId, permissionOverride) ??
    unsupportedError(backend, "queue a start for when there is room") ??
    levelQueueProblem(backend, workLevel, providerId, model);
  if (refusal) return { ...base, ok: false, error: refusal };

  if (issue && !backend.profile.expected?.capabilities?.includes(PROGRESS_CAPABILITY)) {
    return { ...base, ok: false, error: {
      code: "agent_spawn_request_invalid",
      message: "Pass --issue without --when-room; issue assignment requires a started agent.",
    } };
  }

  if (providerId === "auto") {
    const error = autoQueueProblem(backend, executionProfile, worktree);
    if (error) return { ...base, ok: false, error };
    permissionOverride ??= "require_approvals";
  }

  if (runtime === "chat" && PROVIDERS[providerId] && !PROVIDERS[providerId].structuredChat) {
    return {
      ...base,
      ok: false,
      error: {
        code: "agent_spawn_chat_unsupported",
        message: `${providerLabel(providerId)} does not have a chat runtime. Omit --runtime chat or pass --runtime terminal.`,
      },
    };
  }
  const deliveryRefusal = (notifyBatchMs === undefined ? null : backendCapabilityUnsupported(backend, WAKE_POLICY, "hold messages for a digest")) ??
    (providerId === "auto" ? null : await sendDeliveryUnsupported({ providerId, sendDelivery, notifyBatchMs, backend, deadlineMs }));
  if (deliveryRefusal) return { ...base, ok: false, error: deliveryRefusal };

  const parentFields = spawnParentRequestFields(parent, true);
  if (parentFields.parentClient) {
    return {
      ...base,
      ok: false,
      error: {
        code: "agent_spawn_request_invalid",
        message: workLevel
          ? "A start with a parent on another computer cannot wait in line. Omit --when-room to start directly."
          : "Cross-backend --parent cannot wait in line yet; omit --parent or start directly without --when-room.",
      },
    };
  }

  const previewWait = createPreviewWait({ deadlineMs, generatedKey, json, warn });
  const project = await wholeProjectId(projectId, { backend, requestBackend, previewWait });
  if (project.error) return { ...base, ok: false, error: project.error };

  const unattended = nobodyThere &&
    backend.profile.expected?.capabilities?.includes(AGENT_SPAWN_UNATTENDED_CAPABILITY) === true;
  const fixedAccount = !appSelected || noRecovery;
  const accountChoice = executionProfile ? (fixedAccount ? "fixed" : "automatic") : undefined;

  const effectiveInteractionPreference = notifyBatchMs !== undefined ? "native_cli" :
    chatFallback && interactionPreference === "native_cli" && setupCommand === undefined &&
    sendDelivery === undefined && backend.profile?.transport?.kind === "ssh"
      ? undefined
      : interactionPreference;

  const baseReq = {
    schemaVersion: 1,
    idempotencyKey,
    projectId: project.projectId,
    projectPath,
    providerId,
    ...(worktree ? { worktree } : {}),
    ...(permissionOverride === undefined ? {} : { permissionOverride }),
    ...(workLevel === undefined ? {} : { workLevel }),
    ...(model === undefined ? {} : { model }),
    ...(effort === undefined ? {} : { effort }),
    ...(executionProfile ? { executionProfile } : {}),
    ...(effectiveInteractionPreference === undefined ? {} : { interactionPreference: effectiveInteractionPreference }),
    ...(setupCommand === undefined ? {} : { setupCommand }),
    ...(sendDelivery === undefined ? {} : { sendDelivery }),
    ...(notifyBatchMs === undefined ? {} : { notifyBatchMs }),
    ...parentFields,
  };
  const start = startRequest(baseReq, {
    prompt,
    implicitProject,
    name: explicitName || undefined,
    prepareOnly: false,
    accountChoice,
    unattended,
    required: startedByAgent === true && acceptsAgentOrigin(backend.profile) ? [AGENT_ORIGIN] : [],
  });
  delete start.prepareOnly;

  try {
    const response = await queueRequest(
      backend,
      "agent_spawn.queue.enqueue",
      {
        idempotencyKey,
        start,
        ...(issue ? { issue } : {}),
        ...(notify === undefined ? {} : { notify }),
        ...(noRecovery ? { noRecovery: true } : {}),
        ...(ephemeral ? { ephemeral: true } : {}),
      },
      { requestBackend, deadlineMs },
    );
    const result = response.result ?? response;
    return {
      ...base,
      ok: true,
      backendProfileId: backend.profile.id,
      alreadyStarted: result.alreadyStarted === true,
      ...(result.alreadyStarted
        ? { queueId: result.queueId, agentId: result.agentId, operationId: result.operationId }
        : { item: result.item, room: result.room }),
    };
  } catch (error) {
    return { ...base, ok: false, error: queueCatchError(error, backend.profile) };
  }
}

function queueWaitOptions({ backendProfileId: backendId }, queueId) {
  const host = backendId && backendId !== "local" ? backendId : undefined;
  return { queueId, host, backendId };
}

export function formatQueuedRun(report) {
  if (!report.ok) {
    return `${report.error?.remoteCode ?? report.error?.code ?? "queue_failed"}: ${report.error?.message ?? "Could not queue start"}`;
  }
  if (report.alreadyStarted) {
    return `already started (${report.agentId})`;
  }
  const { item } = report;
  const reason = formatQueueWaitReason(item.waitReason, queueWaitOptions(report, item.queueId));
  return `queued #${item.position} (${item.queueId}): ${reason}`;
}

/** Checks whether the target computer is critically short on memory and, if so,
 * atomically enqueues an agent-requested start (or returns the same place in
 * line on idempotent retry). Returns `{ queued: false }` when memory is not
 * short, when the measure is unavailable, or when the backend predates the guard. */
export async function enqueueAgentRunWhenMemoryShort({
  why,
  explicitName,
  issue,
  unattended: nobodyThere = nobodyAtTerminal(),
  appSelected = false,
  implicitProject = false,
  projectId,
  projectPath,
  providerId, workLevel,
  worktree,
  permissionOverride,
  model,
  effort,
  executionProfile,
  setupCommand,
  runtime,
  interactionPreference,
  chatFallback = false,
  parent,
  startedByAgent = false,
  sendDelivery,
  notifyBatchMs,
  notify,
  noRecovery = false,
  ephemeral = false,
  handOffReporters = [],
  handOffWorkers = [],
  prompt,
  idempotencyKey,
  generatedKey = false,
  backend,
  deadlineMs,
  requestBackend,
  environment = process.env,
  json = false,
  warn = (text) => process.stderr.write(text),
} = {}) {
  const caps = backend?.profile?.expected?.capabilities ?? [];
  // Once a memory check is sent, only a definite negative reply lets a
  // start by kind proceed directly. Missing capabilities remain errors.
  const unavailable = (error) => workLevel !== undefined && startedByAgent ? {
    schemaVersion: 1, apiVersion: "dure.run-queue/v1", ok: false, queued: false, state: "error",
    error: error ?? { code: "agent_spawn_request_invalid",
      message: "Dure couldn't check memory for this kind of work on the selected computer. Nothing started." },
  } : { queued: false };
  const levelError = levelQueueProblem(backend, workLevel, providerId, model);
  if (levelError) return unavailable(levelError);
  if (
    !startedByAgent ||
    !backend?.profile ||
    backend.error ||
    worktree?.kind === "cloud" ||
    (providerId === "auto" && autoQueueProblem(backend, executionProfile, worktree)) ||
    !caps.includes(AGENT_SPAWN_QUEUE_CAPABILITY) ||
    (handOffWorkers.length > 0 && !caps.includes(NOTICES_CAPABILITY)) ||
    !caps.includes(AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY)
  ) {
    return unavailable();
  }
  if (runtime === "chat" && PROVIDERS[providerId] && !PROVIDERS[providerId].structuredChat) {
    return unavailable();
  }
  if (providerId === "auto") permissionOverride ??= "require_approvals";
  if (approvalRefusal(backend?.profile, providerId, permissionOverride)) {
    return unavailable();
  }
  if (notifyBatchMs !== undefined && !caps.includes(WAKE_POLICY)) {
    return unavailable();
  }
  const parentFields = spawnParentRequestFields(parent, true);
  // A queue entry cannot carry a parent on another computer. As for
  // plain Auto, keep that parent on a direct start. No enqueue was sent.
  if (parentFields.parentClient) return { queued: false };
  const previewWait = createPreviewWait({ deadlineMs, generatedKey, json, warn });
  const project = await wholeProjectId(projectId, { backend, requestBackend, previewWait });
  if (project.error) return unavailable(project.error);

  const unattended = nobodyThere &&
    caps.includes(AGENT_SPAWN_UNATTENDED_CAPABILITY) === true;
  const fixedAccount = !appSelected || noRecovery;
  const accountChoice = executionProfile ? (fixedAccount ? "fixed" : "automatic") : undefined;
  const effectiveInteractionPreference = notifyBatchMs !== undefined ? "native_cli" :
    chatFallback && interactionPreference === "native_cli" && setupCommand === undefined &&
    sendDelivery === undefined && backend.profile?.transport?.kind === "ssh"
      ? undefined
      : interactionPreference;

  const baseReq = {
    schemaVersion: 1,
    idempotencyKey,
    projectId: project.projectId,
    projectPath,
    providerId,
    ...(worktree ? { worktree } : {}),
    ...(permissionOverride === undefined ? {} : { permissionOverride }),
    ...(workLevel === undefined ? {} : { workLevel }),
    ...(model === undefined ? {} : { model }),
    ...(effort === undefined ? {} : { effort }),
    ...(executionProfile ? { executionProfile } : {}),
    ...(effectiveInteractionPreference === undefined ? {} : { interactionPreference: effectiveInteractionPreference }),
    ...(setupCommand === undefined ? {} : { setupCommand }),
    ...(sendDelivery === undefined ? {} : { sendDelivery }),
    ...(notifyBatchMs === undefined ? {} : { notifyBatchMs }),
    ...parentFields,
  };
  const start = startRequest(baseReq, {
    prompt,
    implicitProject,
    name: explicitName || undefined,
    prepareOnly: false,
    accountChoice,
    unattended,
    baseCommitSha: worktreeBase({ destination: { why } }),
    required: acceptsAgentOrigin(backend.profile) ? [AGENT_ORIGIN] : [],
  });
  delete start.prepareOnly;

  const localCaller = backend.profile?.transport?.kind === "local" ? callerClaim(environment) : null;
  const reporters = Array.isArray(handOffReporters) ? handOffReporters.filter(isDureDomainIdV1) : [];

  try {
    const response = await queueRequest(
      backend,
      "agent_spawn.queue.enqueue",
      {
        idempotencyKey,
        start,
        ...(issue && caps.includes(PROGRESS_CAPABILITY) ? { issue } : {}),
        onlyWhenMemoryShort: true,
        ...(localCaller ? { callerClaim: localCaller } : {}),
        ...(reporters.length > 0 ? { handOffReporters: reporters } : {}),
        ...(handOffWorkers.length ? { handOffWorkers } : {}),
        ...(notify === undefined ? {} : { notify }),
        ...(noRecovery ? { noRecovery: true } : {}),
        ...(ephemeral ? { ephemeral: true } : {}),
      },
      { requestBackend, deadlineMs, extraCapabilities: [
        AGENT_SPAWN_QUEUE_MEMORY_GUARD_CAPABILITY,
        ...(handOffWorkers.length ? [NOTICES_CAPABILITY] : []),
      ] },
    );
    const result = response.result ?? response;
    if (providerId === "auto" && result?.queued !== false && !(result?.queued === true && result.item)) {
      throw new Error("The backend did not confirm whether the start is in line.");
    }
    if (result?.queued !== true || !result.item) {
      return { queued: false };
    }
    const restingAgents = Array.isArray(result.restingAgents) ? result.restingAgents.slice(0, 3) : [];
    const position = result.item.position;
    const host = hostName(backend.profile);
    const finding = why?.reason === "cloud_task_private" && privateFinding(why);
    const message = formatMemoryWaitLine(
      { title: result.item.title, queueId: result.item.queueId, position, restingAgents },
      { host, backendId: backend.profile.id },
    );
    return {
      schemaVersion: 1,
      apiVersion: "dure.run-queue/v1",
      ok: true,
      queued: true,
      state: "waiting_in_line",
      reason: "memory_short",
      backendProfileId: backend.profile.id,
      queueId: result.item.queueId,
      idempotencyKey: result.item.idempotencyKey ?? idempotencyKey,
      position,
      item: result.item,
      room: result.room,
      restingAgents,
      ...(finding ? { placeNotice: { kind: "here", why: { reason: why.reason, kind: why.kind, line: why.line } } } : {}),
      message: finding ? message + "\nIt stays here: " + finding + "." : message,
    };
  } catch (error) {
    const remote = error?.remoteCode ?? error?.code;
    // Only a definite negative memory-guard reply permits direct Auto preparation.
    if (providerId === "auto" || remote === "agent_spawn_idempotency_conflict" || remote === "agent_start_queue_full") {
      return {
        schemaVersion: 1,
        apiVersion: "dure.run-queue/v1",
        ok: false,
        queued: false,
        state: "error",
        error: queueCatchError(error, backend.profile),
      };
    }
    // If the measure cannot be read, the start goes ahead.
    return { queued: false };
  }
}

/** Handles `dure run --when-room` or automatic short-memory queueing for an
 * agent-requested `dure run`. Returns `true` when the command is finished. */
export async function maybeQueueAgentRun(opts, context) {
  if (opts.whenRoom) {
    await runQueuedAgent(opts, context);
    return true;
  }
  if (opts.now || opts.cloud || !context.runParent?.startedByAgent) {
    return false;
  }
  const {
    projectPath, providerId, workLevel, worktree, executionProfile, runInterface,
    runParent, notify, notifyBatchMs, runPrompt, idempotencyKey, handOff, backend, deadlineMs,
  } = context;
  const guarded = await enqueueAgentRunWhenMemoryShort({
    why: context.why,
    explicitName: context.suppliedName,
    issue: opts.issue,
    appSelected: opts.account === undefined,
    implicitProject: !opts.projectSpecified && !opts.pathSpecified,
    projectId: opts.project || undefined,
    projectPath,
    providerId, workLevel,
    worktree,
    permissionOverride: runPermissions(opts).permissionOverride,
    setupCommand: opts.setupCommand,
    model: opts.model,
    effort: opts.effort,
    executionProfile,
    ...runInterface,
    parent: runParent.parent,
    startedByAgent: runParent.startedByAgent,
    sendDelivery: opts.sendDelivery,
    notifyBatchMs,
    notify,
    noRecovery: opts.noRecovery === true,
    ephemeral: opts.ephemeral === true,
    handOffReporters: handOff?.reporters ?? [],
    handOffWorkers: handOff?.workers ?? [],
    prompt: runPrompt,
    idempotencyKey,
    generatedKey: !opts.idempotencyKey,
    backend,
    deadlineMs,
    json: opts.json === true,
  });
  if (guarded.queued) {
    const { queued: _queued, ...jsonPayload } = guarded;
    process.stdout.write(`${opts.json ? JSON.stringify(jsonPayload) : guarded.message}\n`);
    process.exitCode = 0;
    return true;
  }
  if (guarded.ok === false) {
    const { queued: _queued, ...jsonPayload } = guarded;
    process.stdout.write(`${opts.json ? JSON.stringify(jsonPayload) : formatQueuedRun(guarded)}\n`);
    process.exitCode = 2;
    return true;
  }
  return false;
}

/** Runs `dure run --when-room`, writing the output and setting `process.exitCode`. */
async function runQueuedAgent(opts, {
  projectPath, providerId, workLevel, worktree, executionProfile, runInterface,
  runParent, notify, notifyBatchMs, runPrompt, idempotencyKey, backend, deadlineMs,
}) {
  const queued = await enqueueAgentRun({
    explicitName: opts.name,
    issue: opts.issue,
    appSelected: opts.account === undefined,
    implicitProject: !opts.projectSpecified && !opts.pathSpecified,
    projectId: opts.project || undefined,
    projectPath,
    providerId, workLevel,
    worktree,
    permissionOverride: runPermissions(opts).permissionOverride,
    setupCommand: opts.setupCommand,
    model: opts.model,
    effort: opts.effort,
    executionProfile,
    ...runInterface,
    parent: runParent.parent,
    startedByAgent: runParent.startedByAgent,
    sendDelivery: opts.sendDelivery,
    notifyBatchMs,
    notify,
    noRecovery: opts.noRecovery === true,
    ephemeral: opts.ephemeral === true,
    prompt: runPrompt,
    idempotencyKey,
    generatedKey: !opts.idempotencyKey,
    backend,
    deadlineMs,
    json: opts.json === true,
  });
  process.stdout.write(`${opts.json ? JSON.stringify(queued) : formatQueuedRun(queued)}\n`);
  process.exitCode = queued.ok ? 0 : 2;
}

const QUEUE_ACTIONS = new Set(["list", "start", "up", "remove", "limit"]);

export async function collectRunsQueueCommand({
  opts,
  resolveBackend,
  requestBackend = performBackendProfileRequest,
  usage,
}) {
  const sub = opts.rest[1] ?? "list";
  const arg = opts.rest[2];
  const base = { schemaVersion: 1, apiVersion: "dure.runs/v1", action: "queue", subaction: sub };
  const chosenBackend = opts.backendSpecified ? { backendProfileId: opts.backend } : {};
  const invalid = () => ({ ...base, ...chosenBackend, ok: false, error: { code: "runs_request_invalid", message: usage } });

  if (!QUEUE_ACTIONS.has(sub)) return invalid();
  if (opts.first && sub !== "up") return invalid();
  if (sub === "list" && opts.rest.length > 2) return invalid();
  if (["start", "up", "remove"].includes(sub) && (opts.rest.length !== 3 || !isDureDomainIdV1(arg))) return invalid();
  if (sub === "limit" && opts.rest.length > 3) return invalid();

  let maxWorkingUpdate;
  let setsLimit = false;
  if (sub === "limit" && arg !== undefined) {
    setsLimit = true;
    if (arg === "auto") {
      maxWorkingUpdate = null;
    } else if (/^[1-9][0-9]*$/.test(arg) && Number(arg) >= 1 && Number(arg) <= 32) {
      maxWorkingUpdate = Number(arg);
    } else {
      return invalid();
    }
  }

  let backend;
  try {
    backend = await resolveBackend();
    const refusal = unsupportedError(backend, "inspect or manage queued starts");
    if (refusal) return { ...base, ...chosenBackend, ok: false, error: refusal };

    if (sub === "list") {
      const { result } = await queueRequest(backend, "agent_spawn.queue.list", {}, { requestBackend });
      return { ...base, ...chosenBackend, ok: true, items: result.items ?? [], room: result.room };
    }
    if (sub === "start") {
      const { result } = await queueRequest(backend, "agent_spawn.queue.start_now", { queueId: arg }, { requestBackend });
      return {
        ...base,
        ...chosenBackend,
        ok: true,
        queueId: result.queueId,
        ...(result.alreadyStarted ? { alreadyStarted: true, agentId: result.agentId, operationId: result.operationId } : {}),
        ...(result.started === undefined ? {} : { started: result.started }),
      };
    }
    if (sub === "up") {
      const { result } = await queueRequest(
        backend,
        "agent_spawn.queue.reorder",
        { queueId: arg, move: opts.first ? "first" : "up" },
        { requestBackend },
      );
      return { ...base, ...chosenBackend, ok: true, queueId: result.queueId, position: result.position, items: result.items ?? [] };
    }
    if (sub === "remove") {
      const { result } = await queueRequest(backend, "agent_spawn.queue.remove", { queueId: arg }, { requestBackend });
      return { ...base, ...chosenBackend, ok: true, queueId: result.queueId, removed: result.removed };
    }
    const op = setsLimit ? "agent_spawn.queue.limit.set" : "agent_spawn.queue.limit.get";
    const body = setsLimit ? { maxWorking: maxWorkingUpdate } : {};
    const { result } = await queueRequest(backend, op, body, { requestBackend });
    return { ...base, ...chosenBackend, ok: true, room: result.room };
  } catch (error) {
    return { ...base, ...chosenBackend, ok: false, error: queueCatchError(error, backend?.profile) };
  }
}

function formatRoomSummary(room) {
  if (!room) return "";
  const mode = room.configuredMaxWorking == null ? `auto (${room.autoMaxWorking})` : `limit ${room.configuredMaxWorking}`;
  const notes = [
    room.loadLevel === "critical" ? "computer busy" : null,
    room.memoryLevel === "critical" ? "memory tight" : null,
  ].filter(Boolean);
  const extra = notes.length ? `, ${notes.join(", ")}` : "";
  return `Room: ${room.workingAgents}/${room.maxWorking} working (${mode}${extra})`;
}

export function formatRunsQueueCommand(report) {
  if (!report.ok) {
    const code = report.error?.remoteCode ?? report.error?.code ?? "queue_failed";
    const reason = report.error?.waitReason ?? report.error?.details?.waitReason;
    const queueId = report.queueId ?? report.error?.queueId ?? report.error?.details?.queueId;
    const suffix = reason ? `: ${formatQueueWaitReason(reason, queueWaitOptions(report, queueId))}` : "";
    return `${code}: ${report.error?.message ?? "Queue request failed"}${suffix}`;
  }
  switch (report.subaction) {
    case "list": {
      const lines = [];
      if (report.room) lines.push(formatRoomSummary(report.room));
      if (!report.items?.length) {
        lines.push("No work waiting in line.");
        return lines.join("\n");
      }
      lines.push("POS\tID\tPROVIDER\tTITLE\tSTATUS");
      for (const item of report.items) {
        const reason = formatQueueWaitReason(item.waitReason, queueWaitOptions(report, item.queueId));
        lines.push(`#${item.position}\t${item.queueId}\t${providerLabel(item.providerId)}\t${item.title}\t${reason}`);
      }
      return lines.join("\n");
    }
    case "start": {
      const agentId = report.agentId ?? report.started?.receipt?.plan?.agentId ?? "started";
      return `started ${report.queueId} -> ${agentId}`;
    }
    case "up":
      return `moved ${report.queueId} to #${report.position}`;
    case "remove":
      return `removed ${report.queueId}`;
    case "limit":
      return formatRoomSummary(report.room);
    default:
      return "ok";
  }
}
