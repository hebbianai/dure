import { exactKeys, record } from "./contracts/wire-validation.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";
import { GENERATION_FIELDS, boundedString, decimal } from "./session-runtime-projection.mjs";

// Optional Host observations a probe-batch receipt carries, each behind its
// own Hmux capability and flag: receipt readers refuse keys they did not
// request, so a Hmux without the capability is never asked for them.
const PROBE_RECEIPT_PROJECTIONS = Object.freeze([
  { capability: "exact_session_probe_runtime_state_v1", flag: "--include-runtime-state", keys: ["outputSequence", "agentRuntimeState"] },
  { capability: "exact_session_probe_working_directory_v1", flag: "--include-working-directory", keys: ["outputSequence", "workingDirectory"] },
  { capability: "exact_session_probe_semantic_idle_v1", flag: "--include-semantic-idle", keys: ["semanticIdleMs"] },
  { capability: "exact_session_probe_process_load_v1", flag: "--include-process-load", keys: ["processLoad"] },
  { capability: "exact_session_probe_provider_conversation_identity_v1", flag: "--include-provider-conversation-identity",
    keys: ["providerConversationIdentity"] },
]);
// What each optional receipt key must hold. All of them describe a healthy
// exact generation; runtime facts are fenced by its output sequence.
const PROBE_RECEIPT_KEY_VALID = Object.freeze({
  outputSequence: (receipt) => decimal(receipt.outputSequence),
  agentRuntimeState: (receipt) => decimal(receipt.outputSequence),
  workingDirectory: (receipt) => decimal(receipt.outputSequence),
  semanticIdleMs: (receipt) => decimal(receipt.semanticIdleMs),
  processLoad: (receipt) => record(receipt.processLoad),
  providerConversationIdentity: (receipt) => record(receipt.providerConversationIdentity),
});

export function probeProjectionsFor(manifest) {
  return PROBE_RECEIPT_PROJECTIONS.filter((projection) =>
    supportsHmuxCapability(manifest, projection.capability));
}

const PROBE_LIVENESS_BY_STATUS = new Map([
  ["healthy", "alive"],
  ["stale_transport", "dead"],
  ["incompatible_protocol", "dead"],
  ["exited", "dead"],
  ["not_found", "dead"],
  ["generation_changed", "unknown"],
  ["lookup_failed", "unknown"],
  ["unprobed", "unknown"],
]);
export const PROBE_STATUSES_WITH_GENERATION = new Set([
  "healthy",
  "stale_transport",
  "incompatible_protocol",
  "exited",
  "generation_changed",
]);

const DISCOVERY_FAILURES = new Set(["hmux_discovery_failed", "hmux_discovery_root_invalid"]);

/** Optional receipt keys exist only when their flag was requested; any other key is refused. */
function parseProbeBatchPayload(result, targets, projections) {
  const optional = new Set(projections.flatMap((projection) => projection.keys));
  let payload;
  try {
    payload = JSON.parse(result.stdout || "");
  } catch {
    return null;
  }
  if (
    !exactKeys(payload, new Set(["schemaVersion", "complete", "results"])) ||
    payload.schemaVersion !== 1 ||
    typeof payload.complete !== "boolean" ||
    !Array.isArray(payload.results) ||
    payload.results.length !== targets.length
  ) {
    return null;
  }
  const allowed = new Set([
    "sessionId",
    "workspaceId",
    "liveness",
    "status",
    "errorCode",
    ...optional,
    ...GENERATION_FIELDS.map(([field]) => field),
  ]);
  for (let index = 0; index < payload.results.length; index += 1) {
    const receipt = payload.results[index];
    const target = targets[index];
    if (
      !record(receipt) ||
      Object.keys(receipt).some((key) => !allowed.has(key)) ||
      receipt.sessionId !== target.sessionId ||
      receipt.workspaceId !== target.workspaceId ||
      !PROBE_LIVENESS_BY_STATUS.has(receipt.status) ||
      PROBE_LIVENESS_BY_STATUS.get(receipt.status) !== receipt.liveness ||
      (receipt.errorCode !== undefined && !boundedString(receipt.errorCode, 256))
    ) {
      return null;
    }
    const withGeneration = PROBE_STATUSES_WITH_GENERATION.has(receipt.status);
    if ([...optional].some((key) => receipt[key] !== undefined &&
      (receipt.status !== "healthy" || !PROBE_RECEIPT_KEY_VALID[key](receipt)))) {
      return null;
    }
    if (
      GENERATION_FIELDS.some(
        ([field]) =>
          withGeneration
            ? !boundedString(receipt[field], 256)
            : receipt[field] !== undefined,
      )
    ) {
      return null;
    }
  }
  if (
    payload.complete !==
    payload.results.every((receipt) => receipt.liveness !== "unknown")
  ) {
    return null;
  }
  return payload.results;
}

export async function probeSessionBatch({ hmuxCommand, execute, signal, targets, projections, budgetMs, timeoutMs, maxCaptureBytes }) {
  const result = await execute([
    hmuxCommand, "--json", "session", "probe-batch", "--targets-json", JSON.stringify(targets),
    "--probe-budget-ms", String(budgetMs), ...projections.map((projection) => projection.flag),
  ], { timeoutMs, maxCaptureBytes, signal });
  if (result.kind !== "success") return { receipts: null, failure: result };
  const receipts = parseProbeBatchPayload(result, targets, projections);
  return {
    receipts,
    // Hmux still exits 0 when it can't read its discovery root, and says so for every target.
    ...(receipts?.every(({ errorCode }) => DISCOVERY_FAILURES.has(errorCode)) ? { failure: { kind: "nonzero" } } : {}),
    bytes: Buffer.byteLength(result.stdout ?? ""),
  };
}

// Long IDs can reach the process argument limit before the target limit.
// Leave room for quoting and the other arguments on Windows as well.
export function* probeBatches(targets, maxItems) {
  const maxArgumentBytes = 24 * 1024;
  let batch = [];
  let bytes = 2;
  for (const target of targets) {
    const size = Buffer.byteLength(JSON.stringify(JSON.stringify(target))) + 1;
    if (batch.length === maxItems || bytes + size > maxArgumentBytes) {
      yield batch;
      batch = [];
      bytes = 2;
    }
    batch.push(target);
    bytes += size;
  }
  if (batch.length) yield batch;
}
