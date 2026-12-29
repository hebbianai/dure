// Queueing new-agent starts for when computer and login room open (#4858).
// `dure run --when-room` enqueues; `dure runs queue` inspects, starts now,
// moves up, takes out and changes the concurrency limit.

import { createPreviewWait } from "./agent-spawn-preview.mjs";
import { WAKE_POLICY } from "./inbox-wake-policy.mjs";
import { sendDeliveryUnsupported } from "./send-delivery.mjs";
import { approvalCapability, approvalRefusal } from "./permission-override.mjs";
import { AGENT_ORIGIN, AGENT_SPAWN_UNATTENDED_CAPABILITY, acceptsAgentOrigin, queuedAutoProviderProblem, startRequest } from "./agent-start-query.mjs";
import { backendCapabilityUnsupported, backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { nobodyAtTerminal } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { spawnParentRequestFields } from "./contracts/spawn-parent.mjs";
import { wholeProjectId } from "./project-selector.mjs";
import { limitResetTime } from "./usage-pace.mjs";

export const AGENT_SPAWN_QUEUE_CAPABILITY = "agent_spawn.queue.v1";

const PROGRESS_CAPABILITY = "work_claim.progress.v1";

function providerLabel(id) {
  if (!id) return "-";
  if (id === "auto") return "Auto";
  return PROVIDERS[id]?.label ?? id;
}

/** Plain-English reason for CLI output (lower case after the colon). */
export function formatQueueWaitReason(reason) {
  if (!reason) return "starting now";
  switch (reason.kind) {
    case "computer_busy":
      return "waits for room on this computer";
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
      return reason.model ? `model "${reason.model}" is no longer available` : "chosen model is no longer available";
    case "folder_unavailable":
      return reason.trustRequired ? "waits for folder trust" : "project folder is unavailable";
    case "start_blocked":
      return reason.code === "agent_start_queue_unreadable_row"
        ? "needs a newer Dure version"
        : `blocked (${reason.code ?? "start_failed"})`;
    default:
      return "waits for room";
  }
}

function queueRequest(backend, operation, body, { requestBackend, deadlineMs } = {}) {
  const approval = approvalCapability(body.start?.providerId, body.start?.permissionOverride);
  return (requestBackend ?? performBackendProfileRequest)(backend.profile, {
    operation,
    requiredCapabilities: [
      AGENT_SPAWN_QUEUE_CAPABILITY,
      ...(approval ? [approval] : []),
      ...(body.issue ? [PROGRESS_CAPABILITY] : []),
      ...(body.start?.notifyBatchMs === undefined ? [] : [WAKE_POLICY]),
    ],
    body: { schemaVersion: 1, ...body },
    ...(deadlineMs === undefined ? {} : { deadlineMs }),
  });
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

/** Enqueues a `dure run --when-room` start on the target backend. */
export async function enqueueAgentRun({
  explicitName,
  issue,
  unattended: nobodyThere = nobodyAtTerminal(),
  appSelected = false,
  implicitProject = false,
  projectId,
  projectPath,
  providerId,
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
  const refusal = approvalRefusal(backend?.profile, providerId, permissionOverride) ?? unsupportedError(backend, "queue a start for when there is room");
  if (refusal) return { ...base, ok: false, error: refusal };

  if (issue && !backend.profile.expected?.capabilities?.includes(PROGRESS_CAPABILITY)) {
    return { ...base, ok: false, error: {
      code: "agent_spawn_request_invalid",
      message: "Pass --issue without --when-room; issue assignment requires a started agent.",
    } };
  }

  const autoProblem = queuedAutoProviderProblem(providerId);
  if (autoProblem) {
    return {
      ...base,
      ok: false,
      error: {
        code: "agent_spawn_request_invalid",
        message: autoProblem,
      },
    };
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
    await sendDeliveryUnsupported({ providerId, sendDelivery, notifyBatchMs, backend, deadlineMs });
  if (deliveryRefusal) return { ...base, ok: false, error: deliveryRefusal };

  const previewWait = createPreviewWait({ deadlineMs, generatedKey, json, warn });
  const project = await wholeProjectId(projectId, { backend, requestBackend, previewWait });
  if (project.error) return { ...base, ok: false, error: project.error };

  const unattended = nobodyThere &&
    backend.profile.expected?.capabilities?.includes(AGENT_SPAWN_UNATTENDED_CAPABILITY) === true;
  const fixedAccount = !appSelected || noRecovery;
  const accountChoice = executionProfile ? (fixedAccount ? "fixed" : "automatic") : undefined;

  const parentFields = spawnParentRequestFields(parent, true);
  if (parentFields.parentClient) {
    return {
      ...base,
      ok: false,
      error: {
        code: "agent_spawn_request_invalid",
        message: "Cross-backend --parent cannot wait in line yet; omit --parent or start directly without --when-room.",
      },
    };
  }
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

export function formatQueuedRun(report) {
  if (!report.ok) {
    return `${report.error?.remoteCode ?? report.error?.code ?? "queue_failed"}: ${report.error?.message ?? "Could not queue start"}`;
  }
  if (report.alreadyStarted) {
    return `already started (${report.agentId})`;
  }
  const { item } = report;
  return `queued #${item.position} (${item.queueId}): ${formatQueueWaitReason(item.waitReason)}`;
}

/** Runs `dure run --when-room`, writing the output and setting `process.exitCode`. */
export async function runQueuedAgent(opts, {
  projectPath, providerId, worktree, executionProfile, runInterface,
  runParent, notify, notifyBatchMs, runPrompt, idempotencyKey, backend, deadlineMs,
}) {
  const queued = await enqueueAgentRun({
    explicitName: opts.name,
    issue: opts.issue,
    appSelected: opts.account === undefined,
    implicitProject: !opts.projectSpecified && !opts.pathSpecified,
    projectId: opts.project || undefined,
    projectPath,
    providerId,
    worktree,
    permissionOverride: opts.skipPermissions ? "bypass_approvals" : opts.permissionOverride,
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
    const suffix = reason ? `: ${formatQueueWaitReason(reason)}` : "";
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
        lines.push(
          `#${item.position}\t${item.queueId}\t${providerLabel(item.providerId)}\t${item.title}\t${formatQueueWaitReason(item.waitReason)}`,
        );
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
