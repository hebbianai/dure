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
