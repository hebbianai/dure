import { collectAgentRuntimeCommand, STOP_BACKGROUND_WORK_CAPABILITY } from "./agent-runtime-command.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { workLabel } from "./background-work-summary.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { agentRuntimeRepairTarget, MAX_BACKGROUND_PROCESSES, parseAgreedProcesses, processNames } from "./contracts/agent-runtime.mjs";
import { namedMessage } from "./run-reference.mjs";
import { isSourceBusyRefusal, refusalLabel } from "./runtime-source-busy.mjs";

/** The option that agrees to go on without background work, by the IDs it names. */
const WITHOUT_FLAG = "--without-background-work";
const WORK_ID = /^[\w.:+-]{1,128}$/;
export const validWorkIds = (ids) => ids.length > 0 && ids.every((id) => WORK_ID.test(id));

/** The option that agrees to the processes that restart stops, each as its ID
 * and start time (#4681). An ID alone could be another process by then. */
const STOP_FLAG = "--stop-processes";
const STOP_PROCESS = /^([1-9]\d{0,9}):(\d{1,20})$/;
/** The processes that option's value names, or undefined for one it can't take. */
export function parseStopProcesses(value) {
  const listed = value.split(",").map((one) => STOP_PROCESS.exec(one));
  return listed.length <= MAX_BACKGROUND_PROCESSES && listed.every((one) => one && Number(one[1]) > 1 && Number(one[1]) <= 0xffff_ffff)
    ? listed.map(([, processId, startTime]) => ({ processId: Number(processId), startTime })) : undefined;
}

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
 * neither works here. `left` is the work it left, `agreed` what became of the processes it was to stop, and `parked` whether
 * the session did not start again: each runtime read goes through `saw`,
 * which also settles a restart whose answer left that open. The session loses
 * the work for sure; a process its provider detached, as a shell's script is,
 * can run on by itself (#2462), so no words here say the work ended. Dure stops
 * only the processes the person named too (`processes`), which the offer lists
 * with their programs; a backend that names none gets no list (#4681). */
export function switchWithoutBackgroundWork({ agentId, mode, ids = [], processes, left, agreed, command, requestBackend }) {
  const cannot = (backend) => mode !== "native_cli"
    ? { code: "account_switch_source_unavailable", message: `${WITHOUT_FLAG} is for an Agent in a terminal, and this one is a Chat.` }
    : backend.profile?.expected?.capabilities?.includes(STOP_BACKGROUND_WORK_CAPABILITY) ? undefined
    : { code: "backend_transport_profile_capability_missing", message: tooOld(backend) };
  let offered;
  let asked; // A restart the backend's answer left open: its work, and the revision it was asked at.
  let parked = false;
  return {
    get left() { return left; },
    get agreed() { return agreed; },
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
      const listed = work?.map(({ id }) => id).join(",");
      if (!listed || listed === offered || work.every(({ id }) => ids.includes(id)) || cannot(backend)) return undefined;
      offered = listed;
      const { backgroundProcesses, moreBackgroundProcesses } = hold;
      return { withoutWork: command(WITHOUT_FLAG, listed, ...(backgroundProcesses ? [STOP_FLAG,
        backgroundProcesses.map(({ processId, startTime }) => `${processId}:${startTime}`).join(",")] : [])),
        ...(backgroundProcesses ? { backgroundProcesses, moreBackgroundProcesses } : {}) };
    },
    /** Whether it asked for the restart (`asks`), or the `error` that rules
     * it out. Neither while other work runs too or the session works again. */
    async leave(hold, selectionRevision, backend) {
      if (hold.error) return { error: { ...hold.error, message: tooOld(backend) } };
      const work = namedInFull(hold);
      if (!work?.every(({ id }) => ids.includes(id))) return {};
      // Only a backend that names processes takes a list, and one that names
      // none now has nothing to stop.
      const { ok, error, result } = await collectAgentRuntimeCommand({ args: ["hibernate", agentId], expectedRevision: selectionRevision,
        wakeAfterStop: true, stopBackgroundWork: true, ...(hold.backgroundProcesses ? { stopProcesses: processes } : {}), resolveBackend: async () => backend, requestBackend });
      if (ok) {
        left = work;
        agreed = parseAgreedProcesses(result.agreedProcesses);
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
      `The session then loses it and any wakeup it set. ${event.backgroundProcesses
        ? `Dure stops these processes it started: ${processNames(event.backgroundProcesses)}. ${event.moreBackgroundProcesses
          ? `${event.moreBackgroundProcesses} more ${event.moreBackgroundProcesses === 1 ? "isn't" : "aren't"} stopped. ` : ""}Any other script it started`
        : "A script it started"} may run on by itself.`] : []),
  ].join("\n");
}

/** What the switch left behind to go ahead, for its report, and what became of
 * the processes the person agreed to stop for it. */
export const leftWorkLines = (work, agreed) => work ? [`Went on without background work: ${work.map(workLabel).join("; ")}`,
  ...(agreed?.stopped.length ? [`Stopped its processes: ${processNames(agreed.stopped)}.`] : []),
  ...(agreed?.stillRunning.length ? [`Dure tried to stop these processes, but they still ran after the restart: ${processNames(agreed.stillRunning)}.`] : []),
  ...(agreed?.others ? [`Dure stopped none of these, and they still ran after the restart: ${processNames(agreed.others)}.`] : []),
  ...(work.some(({ kind }) => ["shell", "monitor"].includes(kind))
    ? [agreed ? "Any other script it started may still run." : "A script it started may still run."] : [])] : [];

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
    choice.interactionProfile === "structured_protocol" && "a move into Chat",
    choice.moveTo && `a move to ${choice.moveTo.providerId}, account ${choice.moveTo.account.id ?? "default"}`].filter(Boolean).join(", ");
  return cause === undefined
    ? `Waiting until the session is idle, at most until ${new Date(deadlineMs).toISOString()}: ${parts}.`
    : `Ended without being made (${cause}): ${parts}.`;
};
