import { collectAgentRuntimeCommand, STOP_BACKGROUND_WORK_CAPABILITY } from "./agent-runtime-command.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { workLabel } from "./background-work-summary.mjs";
import { isSourceBusyRefusal } from "./contracts/agent-busy-reasons.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { namedMessage } from "./run-reference.mjs";
import { refusalLabel } from "./runtime-source-busy.mjs";

/** The option that agrees to end background work, by the IDs it names. */
const END_WORK_FLAG = "--end-background-work";
const WORK_ID = /^[\w.:+-]{1,128}$/;
export const validWorkIds = (ids) => ids.length > 0 && ids.every((id) => WORK_ID.test(id));

/** The work that holds a waiting switch, when every piece of it has a name
 * here: nobody can agree to end what isn't named. */
const namedInFull = ({ reasonCode, backgroundWork }) => reasonCode === "agent_background_work" &&
  backgroundWork?.items.length > 0 && !backgroundWork.truncated ? backgroundWork.items : undefined;

/** How a --when-idle switch goes on without background work that doesn't end
 * by itself (#2961). `end` ends what the person named (`ids`), only when
 * nothing else runs, by the restart that Update agents' "Restart anyway"
 * asks for: it refuses a running turn, an open question or unsent text, and
 * the change that waits stays. The restarted session is at rest, so its
 * backend then makes the switch. `offer` is the command that agrees to it,
 * once for each set of work. `cannot` says why neither works here. */
export function switchWithoutBackgroundWork({ agentId, mode, ids = [], command, requestBackend }) {
  const cannot = (backend) => mode !== "native_cli"
    ? { code: "account_switch_source_unavailable", message: `${END_WORK_FLAG} is for an Agent in a terminal, and this one is a Chat.` }
    : backend.profile?.expected?.capabilities?.includes(STOP_BACKGROUND_WORK_CAPABILITY) ? undefined
    : { code: "backend_transport_profile_capability_missing", message: `Backend ${backend.profile?.id} is too old to end ` +
      `background work for a switch. ${backendUpdateAdvice(backend.profile)}` };
  let offered;
  return {
    refuses: (backend) => ids.length ? cannot(backend) : undefined,
    offer(hold, backend) {
      const named = namedInFull(hold)?.map(({ id }) => id).join(",");
      if (!named || named === offered || cannot(backend)) return undefined;
      offered = named;
      return command(END_WORK_FLAG, named);
    },
    /** The work it ended, the `error` that rules it out, or nothing: other
     * work runs too, or the session is at work again. */
    async end(hold, selectionRevision, backend) {
      const work = namedInFull(hold);
      if (!work?.every(({ id }) => ids.includes(id))) return undefined;
      const { ok, error } = await collectAgentRuntimeCommand({ args: ["hibernate", agentId], expectedRevision: selectionRevision,
        wakeAfterStop: true, stopBackgroundWork: true, resolveBackend: async () => backend, requestBackend });
      // Without the backend's own answer the restart may be under way, and
      // the next look reads the runtime. A conflict changed nothing.
      if (ok || !error.remoteCode) return { work };
      return isSourceBusyRefusal(error) || error.remoteCode === "agent_runtime_transition_conflict" ? undefined : { error };
    },
  };
}

/** What --when-idle prints while it waits, for each reason it waits on. */
export function formatAccountSwitchWaiting(event, reference) {
  return [`${reference.name}: waiting to switch to account ${event.accountLabel ?? event.account} until the session is idle`,
    `${refusalLabel(event.error)}: ${namedMessage(event.error.message, reference)}`,
    ...(event.withoutWork ? [`To switch without that work, which ends it: ${dureCommandLine(event.withoutWork)}`] : []),
  ].join("\n");
}

/** What the switch ended to go ahead, for its report. */
export const endedWorkLines = (work) => work ? [`Background work ended for the switch: ${work.map(workLabel).join("; ")}`] : [];

/** How a --when-idle wait ended, by `report.waited.outcome`; an Apply the
 * backend admitted at once waited for nothing. */
export const WAITED = {
  answered: ({ waitedMs, reasonCode }) => reasonCode ? [`Waited ${formatDuration(waitedMs)} while the session was busy.`] : [],
  timed_out: ({ waitedMs, backendUnanswered }) => [`Waited ${formatDuration(waitedMs)}, and ` +
    `${backendUnanswered ? "Dure's backend did not answer" : "the session was still not idle"}.`],
  interrupted: ({ waitedMs }) => [`Stopped waiting after ${formatDuration(waitedMs)}.`],
};

/** What waits for the session to be idle, or ended without being made, as a
 * preview's `atRest` holds it: the change its backend keeps (#3902). */
export const waitingLine = ({ choice, deadlineMs, cause }) => {
  const parts = [choice.account && `account ${choice.account.id ?? "default"}`,
    choice.model && `model ${choice.model.id ?? "default"}`, choice.effort && `effort ${choice.effort.id ?? "default"}`,
    choice.interactionProfile === "structured_protocol" && "a move into Chat"].filter(Boolean).join(", ");
  return cause === undefined
    ? `Waiting until the session is idle, at most until ${new Date(deadlineMs).toISOString()}: ${parts}.`
    : `Ended without being made (${cause}): ${parts}.`;
};
