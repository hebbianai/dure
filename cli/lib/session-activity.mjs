// The ACTIVITY column of a listed Session.
import { isSignedOut, sessionAgentState } from "./session-runtime-projection.mjs";

/** A provider that needs input or approval is not merely waiting: the Host's
 * attention is what the person has to act on, so it takes the column. One
 * stopped at its sign-in or at its folder question says so, because that is
 * what it waits for. A failed turn names why it failed when the Host knows,
 * such as error:rate_limit. */
export function activityColumn(session) {
  const state = sessionAgentState(session);
  if (!state) return "-";
  if (isSignedOut(state)) return "signed_out";
  if (session.folderQuestion) return "folder_question";
  if (state.attention !== "none") {
    return state.turnFailure ? `${state.attention}:${state.turnFailure}` : state.attention;
  }
  return state.backgroundWork ? "waiting+background" : state.activity;
}
