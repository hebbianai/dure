export type DictationDiagnosticFault =
  | "xrun" | "realtime_denied" | "device_changed" | "device_busy" | "device_not_available"
  | "host_unavailable" | "invalid_input" | "permission_denied" | "resource_exhausted"
  | "stream_invalidated" | "unsupported_config" | "unsupported_operation" | "backend_error"
  | "other" | "sound_timeout" | "helper_ended" | "helper_io" | "unfollowed"
  | "microphone_missing" | "microphone_unavailable" | "microphone_needs_permission"
  | "recording_failed" | "model_missing" | "model_download_failed" | "model_corrupt"
  | "engine_failed" | "engine_unsupported";
export interface DictationDiagnosticEvent {
  fault: DictationDiagnosticFault;
  firstSeenMs: number;
  lastSeenMs: number;
  count: number;
}
export interface DictationDiagnostics {
  schemaVersion: 1;
  state: "available" | "unavailable";
  events: DictationDiagnosticEvent[];
}
export const DICTATION_DIAGNOSTIC_FAULTS: readonly DictationDiagnosticFault[];
export function parseDictationDiagnostics(value: unknown): DictationDiagnostics | null;
