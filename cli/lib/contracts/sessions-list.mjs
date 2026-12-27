// A backend's `sessions.list` answer, as the CLI and the app read it.
import { exactKeys, record } from "./wire-validation.mjs";

export const SESSION_QUERY_SCHEMA_VERSION = 1;

/** The most rows one list holds, and the most sessions it may be asked to
 * put first (`prioritized`): a backend refuses any other `maxItems`. */
export const MAX_SESSIONS_LIST_ITEMS = 128;

const LIST_KEYS = new Set(["schemaVersion", "complete", "sessions", "truncation"]);

/** A backend's `sessions.list` result: its rows, still unread, and how many
 * it left out; `{ error }` for one that isn't such a result. */
export function parseSessionsListResult(result) {
  if (
    !record(result) ||
    Object.keys(result).some((key) => !LIST_KEYS.has(key)) ||
    result.schemaVersion !== SESSION_QUERY_SCHEMA_VERSION ||
    result.complete !== true ||
    !Array.isArray(result.sessions) ||
    result.sessions.length > MAX_SESSIONS_LIST_ITEMS
  ) {
    return { error: "dure_session_backend_payload_invalid" };
  }
  if (result.truncation === undefined) {
    return { sessions: result.sessions, omittedCount: 0 };
  }
  if (
    !record(result.truncation) ||
    !exactKeys(result.truncation, new Set(["items", "omittedCount"])) ||
    result.truncation.items !== true ||
    !Number.isSafeInteger(result.truncation.omittedCount) ||
    result.truncation.omittedCount < 1
  ) {
    return { error: "dure_session_backend_payload_invalid" };
  }
  return {
    sessions: result.sessions,
    omittedCount: result.truncation.omittedCount,
  };
}
