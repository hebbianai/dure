import { formatBackgroundWork } from "./background-work-summary.mjs";

/** Guidance for an `agent_runtime_source_busy` refusal. The backend sends a
 * typed `reasonCode` naming its Host evidence and, when the provider's records
 * show it, the background work still running or scheduled; this CLI owns the
 * copy.
 * The refusal happens before admission, so nothing was stopped or switched
 * and the same exact command can be retried once the session is idle. */
const REASONS = {
  agent_working: "The session reports work in progress: a running turn, or background shells, subagents or scheduled wakeups still running after the turn ended.",
  agent_background_work: "The session's turn ended, but background work it started (shells, subagents or scheduled wakeups) is still running.",
  agent_attention_required: "The session is waiting for an approval or an answer.",
  agent_starting: "The session is still starting.",
  agent_state_unavailable: "The session has not reported that it is idle.",
  controller_input_pending: "The session has typed input that was not submitted.",
  agent_observation_changed: "The session changed after it was observed idle.",
};

const BACKGROUND_REASONS = new Set(["agent_working", "agent_background_work"]);

// Cron jobs alone do not hold a Terminal account switch, so nobody should
// delete them while something else runs.
const SCHEDULED_BESIDE_RUNNING = "Leave the cron jobs listed below until the running work ends: " +
  "they may not hold this back on their own.";
// They do hold a Chat session, a move to another project and a session whose
// Host predates that, and a recurring one never ends.
const SCHEDULED_GUIDANCE = "A scheduled cron job keeps this session from restarting: to continue now, " +
  "delete it inside the session (Claude Code's CronDelete takes the id listed below) " +
  "and create it again afterwards.";

/** Whether the cron jobs are what holds the session. A session Host that knows
 * says so; for the others, and for Chat, the provider's records decide. */
const onlyScheduled = (reasonCode, work) =>
  work.scheduledOnly ?? (reasonCode === "agent_background_work" && !work.items.length);

/** An error code for text output, with its typed reason when one was sent. */
export function refusalLabel(error) {
  const code = error.remoteCode ?? error.code;
  return error.reasonCode ? `${code} (${error.reasonCode})` : code;
}

export function isSourceBusyRefusal(error) {
  return (error?.remoteCode ?? error?.code) === "agent_runtime_source_busy";
}

/** Replace the transport's generic text on a busy refusal; other errors pass.
 * `interactionProfile` is the refused source's mode, when the caller knows it. */
export function withSourceBusyGuidance(error, providerId, interactionProfile) {
  return isSourceBusyRefusal(error)
    ? { ...error, message: sourceBusyMessage({ reasonCode: error.reasonCode, providerId,
      interactionProfile, backgroundWork: error.backgroundWork }) }
    : error;
}

function sourceBusyMessage({ reasonCode, providerId, interactionProfile, backgroundWork } = {}) {
  return [[
    REASONS[reasonCode] ?? "The session is busy or has unsent input.",
    "Nothing was stopped or switched.",
    "Wait for that work to finish, or finish, answer or stop it inside the session, then run the same command again.",
    // Exiting and its background option exist only in Claude Code's terminal.
    ...(providerId === "claude" && interactionProfile !== "structured_protocol" &&
      BACKGROUND_REASONS.has(reasonCode) ? [
      "In Claude Code, exiting stops its background tasks, and \"Move to background and exit\" keeps the conversation running without a pane on the current account.",
    ] : []),
    ...(backgroundWork?.scheduled?.length
      ? [onlyScheduled(reasonCode, backgroundWork) ? SCHEDULED_GUIDANCE : SCHEDULED_BESIDE_RUNNING] : []),
  ].join(" "), ...(backgroundWork ? formatBackgroundWork(backgroundWork) : [])].join("\n");
}
