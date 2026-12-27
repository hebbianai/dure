import { PROVIDERS } from "./provider-catalog.mjs";

function exitStatus(detail) {
  try {
    return JSON.parse(detail);
  } catch {
    return null;
  }
}

/** What Dure recorded when it lost contact with one Codex Cloud turn
 * (CodexCloudContactLostV1 in dure-app's agent_timeline.rs): the whole
 * reason in words, its cause alone, the code of a cause of Dure's own,
 * whether a message continues the cloud thread, and whether Dure asks for the missed answer itself. Undefined for any other row. */
export function cloudContactLost(body) {
  if (body?.type !== "lifecycle" || body.state !== "session_exited" || typeof body.detail !== "string") return undefined;
  const status = exitStatus(body.detail);
  if (status?.kind !== "codex_cloud_contact_lost" || typeof status.reason !== "string" || typeof status.cause !== "string") return undefined;
  const causeCode = ["restarted", "unrecorded", "unconfirmed"].find((code) => code === status.cause_code);
  return { reason: status.reason, cause: status.cause, causeCode, resumable: status.resumable === true, followed: status.followed === true };
}

/** How a provider session ended, as its `session_exited` timeline row
 * recorded it: `exit 143`, `signal SIGKILL`, or the driver's reason (for
 * example `sdk_stream_failed:result_without_turn`). Null for a clean exit,
 * which says nothing to act on. The desktop chat and `dure transcript` both
 * read it from here. */
export function sessionExitReason(detail) {
  if (detail === null || detail === undefined) return null;
  const status = exitStatus(detail);
  if (typeof status !== "object" || status === null) return detail;
  if (status.code === 0 && !status.signal) return null;
  if (typeof status.signal === "string" && status.signal) return `signal ${status.signal}`;
  if (typeof status.code === "number") return `exit ${status.code}`;
  if (typeof status.reason === "string" && status.reason) return status.reason;
  return detail;
}

/** English shared by the desktop catalog and the standalone CLI. */
export const sessionExitEnglish = Object.freeze({
  backendDown: "It ended while Dure's backend was down.",
  moveFailed: "Dure tried to restart the chat after a Dure update, but it didn't start.",
  moveInterrupted: "Restarting the chat after a Dure update was interrupted.",
  streamFailed: "Dure lost track of Claude.",
  invalidExit: "Claude stopped without saying why.",
  relayError: "Dure lost contact with Claude.",
  unknown: "Dure couldn't tell why the chat ended.",
});

/** The sessionExit catalog entry for a backend reason. Process statuses,
 * timed holds and provider diagnoses already have their own presentation.
 * Only the move and stream failures carry a variable diagnostic suffix. */
export function sessionExitCopy(reason) {
  if (!reason || /^exit -?\d+$|^signal \S+$/u.test(reason) ||
      reason === "runtime_start_failed" || parkedLaunchReason(reason)) return undefined;
  if (reason === "ended_while_backend_was_down") return "backendDown";
  if (reason.startsWith("chat_move_failed:")) return "moveFailed";
  if (reason === "chat_move_interrupted") return "moveInterrupted";
  if (reason.startsWith("sdk_stream_failed:")) return "streamFailed";
  if (reason === "process_exit_invalid") return "invalidExit";
  if (reason === "relay_transport_error") return "relayError";
  return "unknown";
}

/** The newest observed session lifecycle is an exit. Missing rows say
 * nothing about a process, and a later session_ready ends that episode. */
export function observedProviderExit(page) {
  if (!Array.isArray(page?.rows)) return undefined;
  for (let index = page.rows.length - 1; index >= 0; index -= 1) {
    const item = page.rows[index]?.item;
    const body = item?.body;
    if (body?.type !== "lifecycle" || !["session_ready", "session_exited"].includes(body.state)) continue;
    return body.state === "session_exited" && typeof item.itemId === "string"
      ? { itemId: item.itemId, reason: sessionExitReason(body.detail) } : undefined;
  }
  return undefined;
}

/** Only an exhausted restart asks for Resume. An ordinary exit may still
 * be recovering, and a later ready session clears the exit altogether. */
export function parkedLaunchReason(reason) {
  if (typeof reason !== "string") return undefined;
  // Unicode line and paragraph separators can survive the backend's control-character filter.
  const line = reason.replace(/[\r\n\u2028\u2029]/gu, " ");
  const match = /^managed_provider_launch_failed: ([a-z0-9_-]+)(?:: (.+))?$/u.exec(line);
  if (!match) return undefined;
  const [, id, detail] = match;
  return { provider: PROVIDERS[id]?.label ?? id, detail };
}
