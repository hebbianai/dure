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
  if (state.compactingSinceMs !== undefined) {
    return `compacting for ${formatDuration(session.liveness.observedAtMs - state.compactingSinceMs)}`;
  }
  if (state.quietSinceMs !== undefined) {
    return `no output for ${formatDuration(session.liveness.observedAtMs - state.quietSinceMs)}`;
  }
  return state.backgroundWork ? "waiting+background" : state.activity;
}

// Messages that wait, and for how long the oldest has, measured against the
// same observation as IDLE: those the person's input holds back in a terminal,
// or those in a Chat's queue. An agent with such messages is not idle.
export function heldColumn(session) {
  const held = session.heldPrompts ?? session.chatRuntime?.queuedInputs;
  if (!held) return "-";
  const ageMs = session.liveness.observedAtMs - held.sinceMs;
  const notes = [];
  if (!session.heldPrompts && ageMs >= 2 * 60 * 60_000) notes.push("long wait");
  if (held.turnCompletedWhileWaiting) notes.push("still queued after turn");
  return `${held.count} for ${formatDuration(ageMs)}${notes.length ? ` (${notes.join(", ")})` : ""}`;
}
