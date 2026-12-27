import { collectAgentRuntimeCommand, STOP_BACKGROUND_WORK_CAPABILITY } from "./agent-runtime-command.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { workLabel } from "./background-work-summary.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { agentRuntimeRepairTarget } from "./contracts/agent-runtime.mjs";
import { namedMessage } from "./run-reference.mjs";
import { isSourceBusyRefusal, refusalLabel } from "./runtime-source-busy.mjs";

/** The option that agrees to go on without background work, by the IDs it names. */
const WITHOUT_FLAG = "--without-background-work";
const WORK_ID = /^[\w.:+-]{1,128}$/;
export const validWorkIds = (ids) => ids.length > 0 && ids.every((id) => WORK_ID.test(id));

/** The work that holds a waiting switch, when every piece of it has a name
 * here: nobody can agree to lose what isn't named. */
const namedInFull = ({ reasonCode, backgroundWork }) => reasonCode === "agent_background_work" &&
  backgroundWork?.items.length > 0 && !backgroundWork.truncated ? backgroundWork.items : undefined;

const tooOld = (backend) => `Backend ${backend.profile?.id} is too old to leave background work behind for a switch. ` +
  backendUpdateAdvice(backend.profile);

/** Why a switch was not made after the restart that leaves background work behind. */
const NOT_MADE_YET = { code: "account_switch_interrupted", message: "The session was restarted without the named background work, on " +
  "the account it had, but the command stopped waiting before the switch was made." };
const RESTART_OPEN = { code: "account_switch_interrupted", message: "The restart without the named background work was asked " +
  "for, and the command stopped waiting before it learned how that went. The switch was not made." };

/** Refusals of a restart that stopped, or may have stopped, its session. */
const RESTART_STOPS = new Set(["agent_runtime_repair_required", "agent_runtime_stop_outcome_unknown"]);

/** How a --when-idle switch goes on without background work that doesn't end
 * by itself (#2961). `leave` leaves behind what the person named (`ids`), only
 * while the provider's records name nothing else, by the restart that Update
 * agents' "Restart anyway" asks for: it refuses a running turn, an open
 * question or unsent text, and the change that waits stays. The restarted
 * session is at rest, so its backend then makes the switch. `offer` is the
 * command that agrees to it, once for each set of work. `cannot` says why
 * neither works here. `left` is the work it left, and `parked` whether
 * the session did not start again: each runtime read goes through `saw`,
 * which also settles a restart whose answer left that open. The session loses
 * the work for sure; a process its provider detached, as a shell's script is,
 * can run on by itself (#2462), so no words here say the work ended. */
export function switchWithoutBackgroundWork({ agentId, mode, ids = [], left, command, requestBackend }) {
  const cannot = (backend) => mode !== "native_cli"
    ? { code: "account_switch_source_unavailable", message: `${WITHOUT_FLAG} is for an Agent in a terminal, and this one is a Chat.` }
    : backend.profile?.expected?.capabilities?.includes(STOP_BACKGROUND_WORK_CAPABILITY) ? undefined
    : { code: "backend_transport_profile_capability_missing", message: tooOld(backend) };
  let offered;
  let asked; // A restart the backend's answer left open: its work, and the revision it was asked at.
  let parked = false;
  return {
    get left() { return left; },
    get parked() { return parked; },
    /** Why the switch was not made, when a restart came before that. */
    get unmade() { return left ? NOT_MADE_YET : asked ? RESTART_OPEN : undefined; },
    saw(runtime) {
      // Once the switch no longer waits, the runtime tells of the switch.
      const failed = Boolean(runtime.atRest && agentRuntimeRepairTarget(runtime));
      const revision = runtime.state === "stable" ? runtime.receipt?.selectionRevision : undefined;
      if (asked && runtime.atRest && (failed || revision > asked.revision)) left = asked.work;
      if (failed || revision !== undefined) asked = undefined;
      parked = failed && Boolean(left);
    },
    refuses: (backend) => ids.length ? cannot(backend) : undefined,
    offer(hold, backend) {
      const work = namedInFull(hold);
      const named = work?.map(({ id }) => id).join(",");
      if (!named || named === offered || work.every(({ id }) => ids.includes(id)) || cannot(backend)) return undefined;
      offered = named;
      return command(WITHOUT_FLAG, named);
    },
    /** Whether it asked for the restart (`asks`), or the `error` that rules
     * it out. Neither while other work runs too or the session works again. */
    async leave(hold, selectionRevision, backend) {
      if (hold.error) return { error: { ...hold.error, message: tooOld(backend) } };
      const work = namedInFull(hold);
      if (!work?.every(({ id }) => ids.includes(id))) return {};
      const { ok, error } = await collectAgentRuntimeCommand({ args: ["hibernate", agentId], expectedRevision: selectionRevision,
        wakeAfterStop: true, stopBackgroundWork: true, resolveBackend: async () => backend, requestBackend });
      if (ok) {
        left = work;
        return { asks: true };
      }
      if (!error.remoteCode || RESTART_STOPS.has(error.remoteCode)) {
        asked = { work, revision: selectionRevision };
        return { asks: true };
      }
      // A conflict changed nothing.
      return isSourceBusyRefusal(error) || error.remoteCode === "agent_runtime_transition_conflict" ? {} : { error };
    },
  };
}

/** What --when-idle prints while it waits, for each reason it waits on. */
export function formatAccountSwitchWaiting(event, reference) {
  return [`${reference.name}: waiting to switch to account ${event.accountLabel ?? event.account} until the session is idle`,
    `${refusalLabel(event.error)}: ${namedMessage(event.error.message, reference)}`,
    ...(event.withoutWork ? ["To switch without that work, press Ctrl-C and run: " + dureCommandLine(event.withoutWork),
      "The session then loses it and any wakeup it set. A script it started may run on by itself."] : []),
  ].join("\n");
}

/** What the switch left behind to go ahead, for its report. */
export const leftWorkLines = (work) => work ? [`Went on without background work: ${work.map(workLabel).join("; ")}`,
  ...(work.some(({ kind }) => ["shell", "monitor"].includes(kind)) ? ["A script it started may still run."] : [])] : [];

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
