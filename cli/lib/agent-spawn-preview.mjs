import { createHash } from "node:crypto";
import { prepareWithProviderCheck, providerRefusal } from "./contracts/launch-provider.mjs";
import { backendRefusalCode, BackendTransportError } from "./backend-transport-error.mjs";

export const DEFAULT_AGENT_SPAWN_PREVIEW_DEADLINE_MS = 15_000;
export const MAX_AGENT_SPAWN_DEADLINE_MS = 60_000;

// This fact survives copies of the error but stays out of the JSON contract.
// A policy write after planning can also fail under the action "preview".
const previewTimeout = Symbol("preview timeout");

export function previewTimeoutText(error) {
  const timeout = error?.[previewTimeout];
  if (!timeout) return undefined;
  return "The backend did not answer in time. " + (timeout.generatedKey
    ? "Nothing was started."
    : "This command started nothing. Retry with the same --idempotency-key.");
}

/** One command can wait for a project name, a plan and a chat fallback.
 * Count only time spent waiting for those reads, never the launch. */
export function createPreviewWait({ deadlineMs, generatedKey = false, json, warn = (text) => process.stderr.write(text) } = {}) {
  let remaining = 3_000;
  let announced = json === true;
  async function waitFor(read, { retry = false } = {}) {
    const startedAt = Date.now();
    const timer = announced ? undefined : setTimeout(() => {
      announced = true;
      warn("Waiting for the backend to preview the Run...\n");
    }, remaining);
    timer?.unref();
    try {
      return await read();
    } catch (error) {
      if (!retry || !(error instanceof BackendTransportError) || error.code !== "backend_transport_timeout") throw error;
      return await read();
    } finally {
      clearTimeout(timer);
      remaining = Math.max(0, remaining - (Date.now() - startedAt));
    }
  }

  function timeout(error) {
    if (error?.code === "backend_transport_timeout") return { ...error, [previewTimeout]: { generatedKey } };
  }

  return { deadlineMs: deadlineMs ?? DEFAULT_AGENT_SPAWN_PREVIEW_DEADLINE_MS, waitFor, timeout };
}

// Only preparation can exceed the profile deadline. An uncertain Auto
// response stops here. Only a definite pre-plan refusal can repeat.
export function requestPreview(wait, requestBackend, profile, envelope, options, retry) {
  const automatic = envelope.operation === "agent_spawn.start" && envelope.body.providerId === "auto";
  const send = (_, deadlineMs = options.deadlineMs) =>
    requestBackend({ ...profile, deadlineMs }, envelope, {
      ...options, deadlineMs,
      // Keep launch validators out of clients that only use the shared transport.
      ...(automatic ? { readProviderRefusal: providerRefusal } : {}),
    });
  if (automatic) {
    return wait.waitFor(() => prepareWithProviderCheck(envelope.body, send,
      { refusalCode: backendRefusalCode, deadlineMs: options.deadlineMs }));
  }
  return wait.waitFor(send, { retry });
}

export const AGENT_SPAWN_QUERY_SCHEMA_VERSION = 1;

function promptDigest(prompt) {
  return typeof prompt === "string" && prompt.length > 0
    ? `sha256:${createHash("sha256").update(prompt).digest("hex")}`
    : null;
}

export function previewRequest(options) {
  return {
    schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
    idempotencyKey: options.idempotencyKey,
    ...(options.projectId === undefined ? {} : { projectId: options.projectId }),
    ...(options.projectPath === undefined
      ? {}
      : { projectPath: options.projectPath }),
    providerId: options.providerId,
    ...(options.workLevel === undefined ? {} : { workLevel: options.workLevel }),
    ...(options.model === undefined ? {} : { model: options.model }),
    ...(options.effort === undefined ? {} : { effort: options.effort }),
    ...(options.executionProfile === undefined ? {} : { executionProfile: options.executionProfile }),
    ...(options.interactionPreference === undefined ? {} : { interactionPreference: options.interactionPreference }),
    ...(options.providerConversationRef === undefined ? {} : { providerConversationRef: options.providerConversationRef }),
    ...(options.providerConversationFork === undefined ? {} : { providerConversationFork: options.providerConversationFork }),
    ...options.parentFields,
    ...(options.sendDelivery === undefined ? {} : { sendDelivery: options.sendDelivery }),
    agentName: options.agentName,
    ...(options.agentNameSupplied ? { agentNameSupplied: true } : {}),
    worktree: options.worktree,
    ...(options.permissionOverride === undefined
      ? {}
      : { permissionOverride: options.permissionOverride }),
    ...(options.includePresentationProject
      ? { includePresentationProject: true }
      : {}),
    ...(options.includeStartFolder
      ? { includeStartFolder: true }
      : {}),
    promptDigest: promptDigest(options.prompt),
    ...(options.setupCommand === undefined
      ? {}
      : { setupCommand: options.setupCommand }),
  };
}
