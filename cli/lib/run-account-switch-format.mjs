import { scheduledUntold } from "./background-work-summary.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { formatLastTurnFailure } from "./last-turn-failure.mjs";
import { switchAccountArgs } from "./run-account-target.mjs";
import { namedMessage, runCommandLine, withAgentId } from "./run-reference.mjs";
import { conversationHolderSteps, runRecoverySteps } from "./run-recovery.mjs";
import { serversStayingLine } from "./servers-staying.mjs";
import { SHARE_CONVERSATIONS_FLAG, sharingLines, staysBehindLines } from "./account-conversation-sharing.mjs";
import { ownLoginFailure } from "./contracts/agent-login-failures.mjs";
import { isSourceBusyRefusal, isSourceRetained, keptSourceSteps, refusalLabel } from "./runtime-source-busy.mjs";

/** Said when the selected account is one no Agent ran on through Dure yet:
 * its provider may open on a one-time notice that waits for a person. */
const firstAgentLine = ({ selector }) =>
  `The new session may open on a one-time provider notice; check it with ${dureCommandLine(["read", selector])} before sending.`;

/** Said when the selected account is one the recovery list leaves out: at its
 * limit, automatic recovery keeps the Agent there unless a person turned
 * recovery on for it. */
const unlistedLine = (reference, account) => `Account ${account} is not on the recovery list: automatic recovery ` +
  `keeps an agent there at its limit unless recovery was turned on for it with ${runCommandLine(reference, "recovery", "on")}.`;

/** What a preview's Apply does to its source, by `report.source`. */
const SOURCE_PREVIEW = {
  stopped: "This Agent is stopped. Apply restarts it with this account and its retained conversation.",
  running: "Apply restarts this Agent's provider process with this account and the same conversation. " +
    "Background work the session started (shells, subagents or workflows) ends with the old process " +
    "and is not resumed, so let it finish before you apply, or add --when-idle to switch as soon as it is idle.",
};
/** Only a Terminal session switches while it has something scheduled. */
const SCHEDULED_PREVIEW = "Cron jobs and wakeups it scheduled do not hold the switch, " +
  "and the resumed session is told to check them.";

/** Whether a refused switch can be tried again at once rather than once the
 * session is idle: a kept session's refusal and a refused login don't wait
 * on the session (#2662). */
const triesAgainAtOnce = (error) => (isSourceRetained(error) && !isSourceBusyRefusal(error)) ||
  Boolean(ownLoginFailure(error?.remoteCode));

export const confirmedSwitchArgs = (account, anyway, sharesConversations) =>
  switchAccountArgs(account, anyway, "--confirm-restart", ...(sharesConversations?.length ? [SHARE_CONVERSATIONS_FLAG] : []));

const switchCommandLine = (report, reference, ...options) => runCommandLine(reference, "switch-account",
  ...confirmedSwitchArgs(report.accountLabel ?? report.account, report.anyway, report.sharesConversations), ...options);

/** What to run next, by state. The switch is named again while nothing was
 * admitted; only its exact command repeats one whose outcome is unknown. */
const NEXT_STEPS = {
  preview: (report, reference) => [`Apply: ${switchCommandLine(report, reference)}`,
    ...formatLastTurnFailure(report.lastTurnFailure, { ahead: true })],
  not_agreed: (report, reference) => [`Apply and agree: ${switchCommandLine(report, reference)}`],
  not_shared: (report, reference) => ["Nothing was stopped or switched.",
    `Once that is resolved: ${switchCommandLine(report, reference)}`],
  refused: (report, reference, account) => report.waited?.backendUnanswered
    ? [`Once Dure's backend answers: ${switchCommandLine(report, reference, "--when-idle")}`]
    : triesAgainAtOnce(report.error)
      ? keptSourceSteps(report.error, switchCommandLine(report, reference), account)
      : report.asksOnce
        ? [`Retry once the session is idle: ${switchCommandLine(report, reference)}`,
          "--when-idle asked once: another switch is under way for this Agent, and none can wait beside it.",
          `To have this one wait, cancel that one first. Its preview: ${dureCommandLine(report.continuation.cancelPending)}`]
        : report.fromSelf
          ? [`To schedule this switch for when this turn ends: ${switchCommandLine(report, reference, "--when-idle")}`]
          : [`Retry once the session is idle: ${switchCommandLine(report, reference)}`,
            `Or wait and switch as soon as it is idle: ${switchCommandLine(report, reference, "--when-idle")}`],
  waiting: (report) => [`Status: ${dureCommandLine(report.continuation.status)}`,
    "Running the switch again is not needed.",
    ...formatLastTurnFailure(report.lastTurnFailure, { ahead: true })],
  unconfirmed: (report, reference) => [
    `Status: ${runCommandLine(reference, "show")}`,
    `Retry: ${dureCommandLine(report.continuation.retry)}`,
    // A switch the backend may keep is asked for again by name: that command
    // reads what the Agent runs on and what waits, and asks only for the rest.
    report.waited || report.continuation?.retry?.includes("--when-idle")
      ? "The switch may have happened, or may wait at the backend. This retry reads both, so it never switches twice."
      : "The switch may have happened. Only this exact retry is safe to repeat; do not switch by name again.",
  ],
  // The switch committed, and Hmux still holds the restart that followed it.
  running: (report, reference) => [...runRecoverySteps(report.restart, reference),
    ...scheduledUntold(report.result?.receipt)],
  exited: (report, reference) => [
    ...(report.restart ? ["The provider exited as it started on the new account, and nothing is running now."] : []),
    // Its restart was refused because the conversation went on in another
    // session: only that session's Agent continues it (#2958).
    ...(report.restart?.writer ? conversationHolderSteps(report.restart.heldBy, reference.backendId)
      : [`Resume: ${runCommandLine(reference, "resume", "--confirm-restart")}`]),
    ...scheduledUntold(report.result?.receipt),
  ],
  completed: (report, reference) => [
    ...(report.restart ? ["The provider exited as it started on the new account; restarted the same conversation.",
      ...scheduledUntold(report.result?.receipt)] : []),
    ...formatLastTurnFailure(report.lastTurnFailure),
  ],
  unchanged: (_report, reference) => [
    "This Agent already uses this account, so nothing was switched or restarted.",
    `If its provider has stopped: ${runCommandLine(reference, "resume", "--confirm-restart")}`,
  ],
};

/** After the switch: where the old folders are, when files are only there. */
const oldFolderLines = (report) => {
  const behind = staysBehindLines(report);
  return behind.length ? ["The old folders stay as they were:",
    ...report.sharesConversations.map(({ accountLabel, keptFolder }) => `  ${accountLabel}: ${keptFolder}`), ...behind] : [];
};

/** How a --when-idle wait ended, by `report.waited.outcome`; an Apply the
 * backend admitted at once waited for nothing. */
const WAITED = {
  answered: ({ waitedMs, reasonCode }) => reasonCode ? [`Waited ${formatDuration(waitedMs)} while the session was busy.`] : [],
  timed_out: ({ waitedMs, backendUnanswered }) => [`Waited ${formatDuration(waitedMs)}, and ` +
    `${backendUnanswered ? "Dure's backend did not answer" : "the session was still not idle"}.`],
  interrupted: ({ waitedMs }) => [`Stopped waiting after ${formatDuration(waitedMs)}.`],
};

/** What waits for the session to be idle, or ended without being made, as a
 * preview's `atRest` holds it: the change its backend keeps (#3902). */
const waitingLine = ({ choice, deadlineMs, cause }) => {
  const parts = [choice.account && `account ${choice.account.id ?? "default"}`,
    choice.model && `model ${choice.model.id ?? "default"}`, choice.effort && `effort ${choice.effort.id ?? "default"}`,
    choice.interactionProfile === "structured_protocol" && "a move into Chat"].filter(Boolean).join(", ");
  return cause === undefined
    ? `Waiting until the session is idle, at most until ${new Date(deadlineMs).toISOString()}: ${parts}.`
    : `Ended without being made (${cause}): ${parts}.`;
};

/** What --when-idle prints while it waits, for each reason it waits on.
 * `--json` prints the event itself. */
export function formatAccountSwitchWaiting(event, reference) {
  return [`${reference.name}: waiting to switch to account ${event.accountLabel ?? event.account} until the session is idle`,
    `${refusalLabel(event.error)}: ${namedMessage(event.error.message, reference)}`].join("\n");
}

export function formatRunAccountSwitch(report, reference) {
  if (report.error?.code === "account_switch_limit_reached") return report.error.message;
  const account = report.accountLabel ?? report.account;
  if (report.cancels) {
    const preview = report.state === "preview";
    return withAgentId([
      `${reference.name}: account ${account} (${report.state})`,
      ...(report.error ? [report.error.message] : []),
      ...(report.atRest ? [waitingLine(report.atRest)] : []),
      preview ? `This cancels the pending switch to ${report.cancels}. The Agent stays on ${account} and doesn't restart.`
        : report.restMade ? `Canceled the pending switch to ${report.cancels}. The Agent stayed on ${account}, and what ` +
          "else waited was made now, as its session was idle."
        : `Canceled the pending switch to ${report.cancels}. The Agent stayed on ${account} without restarting.`,
      ...(preview ? [`Apply: ${dureCommandLine(report.continuation.start)}`] : []),
    ], reference).join("\n");
  }
  if (report.state === "scheduled") {
    return withAgentId([
      `${reference.name}: account ${account} (scheduled)`,
      "This switch happens when this turn ends, once the session is idle.",
      `Waits until ${new Date(report.atRest.deadlineMs).toISOString()}.`,
      `Take it back: ${dureCommandLine(report.continuation.cancel)}`,
      ...(report.accountAgentRan === false ? [firstAgentLine(reference)] : []),
      ...(report.recoveryListed === false ? [unlistedLine(reference, account)] : []),
      ...(report.serversStaying ? [serversStayingLine(report.serversStaying)] : []),
    ], reference).join("\n");
  }
  return withAgentId([
    `${reference.name}: account ${account} (${report.state ?? "unavailable"})`,
    ...(report.atRest ? [waitingLine(report.atRest)] : []),
    ...(report.state === "preview" && report.replaces ? [`This replaces the pending switch to ${report.replaces}.`] : []),
    ...(report.state === "preview" && SOURCE_PREVIEW[report.source] ? [SOURCE_PREVIEW[report.source]] : []),
    ...(report.state === "preview" && report.source === "running" &&
      report.target === "terminal" ? [SCHEDULED_PREVIEW] : []),
    ...(["preview", "not_agreed"].includes(report.state) ? sharingLines(report) : []),
    ...(report.state === "completed" && report.conversationId ? [`Conversation: ${report.conversationId}`] : []),
    ...(report.state === "completed" ? oldFolderLines(report) : []),
    ...(["preview", "completed"].includes(report.state) && report.accountAgentRan === false ? [firstAgentLine(reference)] : []),
    ...(["preview", "completed"].includes(report.state) && report.recoveryListed === false
      ? [unlistedLine(reference, account)] : []),
    ...(["preview", "completed"].includes(report.state) && report.serversStaying ? [serversStayingLine(report.serversStaying)] : []),
    ...(report.waited ? WAITED[report.waited.outcome](report.waited) : []),
    ...(report.restMade ? ["What else waited for the Agent was made as the command stopped waiting, since its session was idle."] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ` +
      namedMessage(report.error.message ?? "Account switch failed", reference)] : []),
    ...(report.runningAgentId ? [`Open: ${runCommandLine({ selector: report.runningAgentId,
      backendId: reference.backendId }, "open")} --space <space-id>`] : []),
    ...(NEXT_STEPS[report.state]?.(report, reference, account) ?? []),
  ], reference).join("\n");
}
