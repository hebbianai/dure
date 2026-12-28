// One bounded public projection for the desktop producer and CLI reader.
// Rows name only closed dictation fault kinds — never sound, text, or OS messages.
export const DICTATION_DIAGNOSTIC_FAULTS = Object.freeze([
  "xrun", "realtime_denied", "device_changed", "device_busy", "device_not_available",
  "host_unavailable", "invalid_input", "permission_denied", "resource_exhausted",
  "stream_invalidated", "unsupported_config", "unsupported_operation", "backend_error",
  "other", "sound_timeout", "helper_ended", "helper_io", "unfollowed",
  "microphone_missing", "microphone_unavailable", "microphone_needs_permission",
  "recording_failed", "model_missing", "model_download_failed", "model_corrupt",
  "engine_failed", "engine_unsupported",
]);
const MAX_DICTATION_DIAGNOSTIC_EVENTS = 64;

export function parseDictationDiagnostics(value) {
  if (value?.schemaVersion !== 1 || !["available", "unavailable"].includes(value.state) ||
      !Array.isArray(value.events) || value.events.length > MAX_DICTATION_DIAGNOSTIC_EVENTS ||
      (value.state === "unavailable" && value.events.length !== 0)) return null;
  const events = [];
  for (const event of value.events) {
    if (!event || !DICTATION_DIAGNOSTIC_FAULTS.includes(event.fault) ||
        !Number.isSafeInteger(event.firstSeenMs) || event.firstSeenMs < 0 ||
        !Number.isSafeInteger(event.lastSeenMs) || event.lastSeenMs < event.firstSeenMs ||
        !Number.isInteger(event.count) || event.count < 1 || event.count > 0xffff_ffff) return null;
    events.push({ fault: event.fault, firstSeenMs: event.firstSeenMs,
      lastSeenMs: event.lastSeenMs, count: event.count });
  }
  return { schemaVersion: 1, state: value.state, events };
}
