/** Every `reasonCode` the backend gives when a session is too busy for an
 * idle-only change: on `agent_runtime_source_busy` before admission, and on
 * `agent_runtime_source_retained` when its stop finds the session busy
 * (#2662). The CLI and the desktop app read it here, and Rust's
 * `AgentBusyReason` test reads this file. */
export const AGENT_BUSY_REASONS = Object.freeze([
  "agent_state_unavailable",
  "agent_starting",
  "agent_working",
  "agent_background_work",
  "agent_attention_required",
  "controller_input_pending",
  "agent_observation_changed",
  "agent_provider_limit",
]);

const BUSY = new Set(AGENT_BUSY_REASONS);

/** Whether the backend refused an idle-only change because the session is
 * busy: before admission, or from the stop that then kept it as it was.
 * Nothing changed either way, and a later idle moment can admit the same
 * change. A kept session with any other cause is not busy. */
export const isSourceBusyRefusal = (code, reasonCode) =>
  code === "agent_runtime_source_busy" ||
  (code === "agent_runtime_source_retained" && BUSY.has(reasonCode));
