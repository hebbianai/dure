// The ACTIVITY and HELD columns of a listed Session.
import { formatDuration } from "./hub-run-records.mjs";
import { isSignedOut, sessionAgentState } from "./session-runtime-projection.mjs";

/** A provider that needs input or approval is not merely waiting: the Host's
 * attention is what the person has to act on, so it takes the column. One
 * stopped at its sign-in, its folder question or its Code Mode question says
 * so, because that is what it waits for, as does a Chat whose prompt waits for
 * its own login (#2662). A failed turn names why it failed when the Host
 * knows, such as error:rate_limit. */
export function activityColumn(session) {
  const state = sessionAgentState(session);
  if (!state) return "-";
  if (isSignedOut(state) || session.chatRuntime?.reasonCode) return "signed_out";
  if (session.folderQuestion) return "folder_question";
  if (state.startupGate === "code_mode") return "code_mode_question";
  if (state.attention !== "none") {
    return state.turnFailure ? `${state.attention}:${state.turnFailure}` : state.attention;
  }
  return state.backgroundWork ? "waiting+background" : state.activity;
}

// Messages the person's input holds back, and for how long, measured against the
// same observation as IDLE. An agent with held messages is not idle.
export function heldColumn(session) {
  const held = session.heldPrompts;
  return held
    ? `${held.count} for ${formatDuration(session.liveness.observedAtMs - held.sinceMs)}`
    : "-";
}
