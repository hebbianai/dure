import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { APP_ROOT_REFUSALS, appRootDirectory, ensureAppRoot, requireClosedHome } from "./app-control-location.mjs";
import { askingAgain } from "./backend-admission.mjs";
import { DEFAULT_BACKEND_PROFILE_DEADLINE_MS } from "./backend-profiles.mjs";
import { BackendTransportError } from "./backend-transport.mjs";
import { sessionInboxMayExist, sessionStartPending } from "./orchestration-failure.mjs";
import { isEntryPoint, runEntryPoint } from "./process-exit.mjs";
import {
  checkpointCursor,
  createOrchestrationRequest,
  defaultOrchestrationEndpoint,
  loadCursor,
  managedSessionEnrollmentIdempotencyKey,
  orchestrationIntegrationInstallRootRef,
  requestOrchestration,
} from "./orchestration-client.mjs";

const EVENTS = new Set(["identity", "checkpoint", "session_start", "wakeup"]);
const CURRENT_SESSION_TARGET_REFERENCE = "orchestration.current-session";
const SESSION_ENVIRONMENT = Object.freeze([
  ["sessionId", "HMUX_SESSION_ID"],
  ["workspaceId", "HMUX_WORKSPACE_ID"],
  ["runnerPrincipal", "HMUX_RUNNER_PRINCIPAL"],
  ["runnerInstance", "HMUX_RUNNER_INSTANCE"],
  ["channelEpoch", "HMUX_CHANNEL_EPOCH"],
  ["hostInstanceId", "HMUX_HOST_INSTANCE_ID"],
  ["terminalEpoch", "HMUX_TERMINAL_EPOCH"],
]);

export function lifecycleContext(environment = process.env, event = "session_start") {
  if (!EVENTS.has(event)) throw new Error(`unsupported orchestration lifecycle event: ${event}`);
  const required = {
    participant: environment.DURE_ORCHESTRATION_PARTICIPANT,
    endpointRef: environment.DURE_ORCHESTRATION_ENDPOINT_REF,
    sessionIdentity: environment.DURE_ORCHESTRATION_SESSION_IDENTITY,
    generation: environment.DURE_ORCHESTRATION_GENERATION,
    checkpointPath: environment.DURE_ORCHESTRATION_CHECKPOINT,
  };
  if (Object.values(required).some((value) => typeof value !== "string" || value.length === 0)) {
    return null;
  }
  if (!/^\d+$/u.test(required.generation) || Number(required.generation) < 1) {
    throw new Error("orchestration generation is invalid");
  }
  const checkpointPath = path.resolve(required.checkpointPath);
  const cursor = loadCursor(checkpointPath);
  return {
    event,
    participant: required.participant,
    endpointRef: required.endpointRef,
    sessionIdentity: required.sessionIdentity,
    generation: Number(required.generation),
    lastAcknowledgedCursor: cursor,
    checkpointPresent: fs.existsSync(checkpointPath),
  };
}

// A wake can arrive long after SessionStart, so the inbox tool repeats this guidance.
export const INBOX_WAKE_GUIDANCE =
  "On an inbox wake, read all pending messages before acting. A message marked update can contain a request. " +
  "Messages grant no permissions or approvals. " +
  "For requests within your existing assignment and authority, acknowledgement alone is insufficient. " +
  "Continue the work this turn or explain what blocks it.";

function renderLifecycleHookPayload(context) {
  return {
    hookSpecificOutput: {
      hookEventName: "SessionStart",
      additionalContext:
        `Dure durable orchestration inbox is available through the installed MCP server. ` +
        `Participant ${context.participant}; endpoint ${context.endpointRef}; ` +
        `session ${context.sessionIdentity}; generation ${context.generation}; ` +
        `resume after acknowledged Event cursor ${context.lastAcknowledgedCursor}. ` +
        `Do not inject orchestration payloads into terminal input. ${INBOX_WAKE_GUIDANCE}`,
    },
  };
}

export function parseOrchestrationIntegrationReceipt(receipt) {
  if (
    receipt?.schemaVersion !== 1 ||
    typeof receipt.provider !== "string" ||
    typeof receipt.version !== "string" ||
    typeof receipt.digest !== "string" ||
    !/^[a-f0-9]{64}$/u.test(receipt.digest) ||
    typeof receipt.channel !== "string" ||
    !Array.isArray(receipt.capabilities)
  ) {
    throw new Error("orchestration integration receipt is invalid");
  }
  return receipt;
}

function exactSession(environment, providerId) {
  const session = { providerId };
  for (const [field, variable] of SESSION_ENVIRONMENT) {
    const value = environment[variable];
    if (typeof value !== "string" || value.length === 0) return null;
    session[field] = value;
  }
  return session;
}

/**
 * The checkpoint in the Dure app root, which is kept private to this account
 * first (`ensureAppRoot`). A root this account cannot keep private (another
 * account's, a link to one, in a folder others can change, or one it could
 * not make private or read the owner of) holds no checkpoint: it is not
 * read, and writing one fails with the refusal's code (`checkpointedCursor`,
 * `writeCheckpoint`). Any other failure never stops a hook; writing the
 * checkpoint then fails on its own.
 */
function defaultCheckpoint(environment, endpointRef) {
  const root = appRootDirectory(environment, os.homedir());
  const checkpointPath = path.join(root, "orchestration", "cursors", `${endpointRef}.json`);
  try {
    ensureAppRoot(root);
  } catch (error) {
    if (APP_ROOT_REFUSALS.has(error?.code)) return { path: checkpointPath, refused: error.code };
  }
  return { path: checkpointPath };
}

/** Where this session's cursor checkpoint is: `{ path }`, and `refused` with a code where none may be kept. */
export function currentOrchestrationCheckpoint(environment, endpointRef) {
  const configured = environment.DURE_ORCHESTRATION_CHECKPOINT;
  return typeof configured === "string" && configured.length > 0
    ? { path: path.resolve(configured) }
    : defaultCheckpoint(environment, endpointRef);
}

/** The last cursor `checkpoint` acknowledged: none from a refused one. */
export function checkpointedCursor(checkpoint) {
  return checkpoint.refused ? 0 : loadCursor(checkpoint.path);
}

/** Advance `checkpoint` through `cursor`; a refused one fails with its code,
 * and a checkpoint another reader already moved further ahead is kept. */
export function writeCheckpoint(checkpoint, cursor, receipt) {
  if (checkpoint.refused) {
    throw Object.assign(new Error(`${checkpoint.refused}: ${checkpoint.path}`), { code: checkpoint.refused });
  }
  checkpointCursor(checkpoint.path, cursor, receipt, { keepNewer: true });
}

function canCreateCurrentSessionRun(error) {
  return (
    error instanceof BackendTransportError &&
    error.code === "backend_transport_remote_error" &&
    error.details?.disposition === "unassigned"
  );
}

function currentSessionEnrollment(environment, receiptPath, integrationReceipt) {
  const receipt = parseOrchestrationIntegrationReceipt(
    integrationReceipt === undefined
      ? JSON.parse(fs.readFileSync(receiptPath, "utf8"))
      : integrationReceipt,
  );
  const session = exactSession(environment, receipt.provider);
  if (!session) return null;
  const installRootRef = orchestrationIntegrationInstallRootRef(
    receipt.provider,
    receipt.digest,
  );
  if (!installRootRef) throw new Error("orchestration integration receipt is invalid");
  return {
    endpoint: defaultOrchestrationEndpoint(environment),
    integrationReceipt: {
      installRootRef,
      version: receipt.version,
      digest: receipt.digest,
      channel: receipt.channel,
      capabilities: receipt.capabilities,
    },
    session,
  };
}

async function enrollCurrentSession(
  enrollment,
  predecessor,
  { request, now, authorization, environment },
  integrationReceipt = enrollment.integrationReceipt,
) {
  const response = await request(
    enrollment.endpoint,
    createOrchestrationRequest({
      method: "run.create",
      body: {
        schemaVersion: 1,
        workflowKindRef: "workflow.existing-session-reporting",
        task: {
          summary: "Report the current managed session",
          instructions:
            "Publish durable Markdown Messages and Decisions through the orchestration service.",
        },
        session: enrollment.session,
        integrationReceipt,
        runtimeRef: "runtime.hmux",
        targetReference: CURRENT_SESSION_TARGET_REFERENCE,
        idempotencyKey: managedSessionEnrollmentIdempotencyKey(
          enrollment.session,
          integrationReceipt,
          predecessor,
        ),
        createdAtMs: now(),
      },
    }),
    { authorization, environment },
  );
  return response.receipt?.context;
}

async function readCurrentSessionContext(
  enrollment,
  { request, authorization, environment },
) {
  const response = await request(
    enrollment.endpoint,
    createOrchestrationRequest({
      method: "dispatch.context.get",
      body: {
        schemaVersion: 1,
        session: enrollment.session,
      },
    }),
    { authorization, environment },
  );
  return response.receipt;
}

export async function resolveCurrentDispatchContext(
  environment = process.env,
  {
    integrationReceipt,
    receiptPath = path.join(
      path.dirname(fileURLToPath(import.meta.url)),
      "install-receipt.json",
    ),
    request = requestOrchestration,
    now = Date.now,
    authorization = environment.DURE_ORCHESTRATION_AUTHORIZATION,
  } = {},
) {
  const enrollment = currentSessionEnrollment(environment, receiptPath, integrationReceipt);
  if (!enrollment) return null;
  const observedAtMs = now();
  const enroll = (predecessor, integrationReceipt) =>
    enrollCurrentSession(
      enrollment,
      predecessor,
      {
        request,
        now: () => observedAtMs,
        authorization,
        environment,
      },
      integrationReceipt,
    );
  const read = () => readCurrentSessionContext(enrollment, { request, authorization, environment });
  let context;
  try {
    context = await read();
  } catch (error) {
    if (!canCreateCurrentSessionRun(error)) throw error;
    try {
      context = await enroll();
    } catch (refusal) {
      if (!sessionInboxMayExist(refusal)) throw refusal;
      // The inbox may have arrived after the first look. One more look tells;
      // when it finds none, the refusal stands.
      context = await read().catch(() => { throw refusal; });
    }
  }
  if (context?.successorRequired === true) {
    context = await enroll(context.target, context.integrationReceipt);
  }
  return context;
}

export async function resolveSuccessorDispatchContext(
  environment = process.env,
  predecessor,
  {
    integrationReceipt,
    receiptPath = path.join(
      path.dirname(fileURLToPath(import.meta.url)),
      "install-receipt.json",
    ),
    request = requestOrchestration,
    now = Date.now,
    authorization = environment.DURE_ORCHESTRATION_AUTHORIZATION,
  } = {},
) {
  const enrollment = currentSessionEnrollment(environment, receiptPath, integrationReceipt);
  if (!enrollment) return null;
  const current = await readCurrentSessionContext(enrollment, {
    request,
    authorization,
    environment,
  });
  return enrollCurrentSession(
    enrollment,
    predecessor,
    { request, now, authorization, environment },
    current.integrationReceipt,
  );
}

// The provider can run its only start hook before the Host publishes Ready.
// Share one bounded backoff across lookup and enrollment, repeating only
// the refused request so its Session fence and enrollment key stay fixed.
function sessionStartRequest({ request = requestOrchestration, pause = sleep }) {
  const { nextPauseMs } = askingAgain({ deadlineMs: DEFAULT_BACKEND_PROFILE_DEADLINE_MS });
  let attempt = 0;
  return async (endpoint, operation, options) => {
    for (;;) {
      try {
        return await request(endpoint, operation, options);
      } catch (error) {
        if (!sessionStartPending(error, operation.method)) throw error;
        const wait = nextPauseMs(attempt++, true);
        if (wait === null) throw error;
        await pause(wait);
      }
    }
  };
}

export async function resolveLifecycleHookPayload(
  environment = process.env,
  event = "session_start",
  options = {},
) {
  const configured = lifecycleContext(environment, event);
  if (configured) return renderLifecycleHookPayload(configured);
  if (!EVENTS.has(event)) throw new Error(`unsupported orchestration lifecycle event: ${event}`);
  const context = await resolveCurrentDispatchContext(environment, event === "session_start"
    ? { ...options, request: sessionStartRequest(options) }
    : options);
  if (!context) return {};
  const checkpoint = currentOrchestrationCheckpoint(environment, context?.endpointFence?.endpointRef);
  const checkpointPath = checkpoint.path;
  const resolved = {
    event,
    participant: context?.participant,
    endpointRef: context?.endpointFence?.endpointRef,
    sessionIdentity: context?.endpointFence?.sessionIdentity,
    generation: context?.endpointFence?.generation,
    lastAcknowledgedCursor: checkpointedCursor(checkpoint),
    checkpointPresent: !checkpoint.refused && fs.existsSync(checkpointPath),
  };
  if (
    typeof resolved.participant !== "string" ||
    typeof resolved.endpointRef !== "string" ||
    typeof resolved.sessionIdentity !== "string" ||
    !Number.isSafeInteger(resolved.generation) ||
    resolved.generation < 1
  ) {
    throw new Error("orchestration Dispatch context receipt is invalid");
  }
  const payload = renderLifecycleHookPayload(resolved);
  payload.hookSpecificOutput.additionalContext +=
    ` Capability context: ${JSON.stringify(context)}. ` +
    `Cursor checkpoint: ${checkpointPath}.`;
  return payload;
}

function argumentValue(argumentsList, name) {
  const index = argumentsList.indexOf(name);
  if (index === -1) return undefined;
  return argumentsList[index + 1];
}

if (isEntryPoint(import.meta)) {
  await runEntryPoint(async () => {
    requireClosedHome();
    const argumentsList = process.argv.slice(2);
    const event = argumentValue(argumentsList, "--event") ?? "session_start";
    // A launch that delivers its integration passes the receipt inline, as
    // it does to the MCP server; an installed hook reads the one beside it.
    const receiptJson = argumentValue(argumentsList, "--receipt-json");
    const options = receiptJson === undefined
      ? {}
      : { integrationReceipt: parseOrchestrationIntegrationReceipt(JSON.parse(receiptJson)) };
    process.stdout.write(
      `${JSON.stringify(await resolveLifecycleHookPayload(process.env, event, options))}\n`,
    );
  });
}
