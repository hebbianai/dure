/** How a provider session ended, as its `session_exited` timeline row
 * recorded it: `exit 143`, `signal SIGKILL`, or the driver's reason (for
 * example `sdk_stream_failed:result_without_turn`). Null for a clean exit,
 * which says nothing to act on. The desktop chat and `dure transcript` both
 * read it from here. */
export function sessionExitReason(detail) {
  if (detail === null || detail === undefined) return null;
  let status;
  try {
    status = JSON.parse(detail);
  } catch {
    return detail;
  }
  if (typeof status !== "object" || status === null) return detail;
  if (status.code === 0 && !status.signal) return null;
  if (typeof status.signal === "string" && status.signal) return `signal ${status.signal}`;
  if (typeof status.code === "number") return `exit ${status.code}`;
  if (typeof status.reason === "string" && status.reason) return status.reason;
  return detail;
}
