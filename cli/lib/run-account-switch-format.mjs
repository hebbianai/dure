import { leftWorkLines, WAITED, waitingLine } from "./account-switch-wait.mjs";
import { scheduledUntold } from "./background-work-summary.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatLastTurnFailure } from "./last-turn-failure.mjs";
import { switchAccountArgs } from "./run-account-target.mjs";
import { namedMessage, runCommandLine, withAgentId } from "./run-reference.mjs";
import { conversationHolderSteps, runRecoverySteps } from "./run-recovery.mjs";
import { serversStayingLine } from "./servers-staying.mjs";
import { SHARE_CONVERSATIONS_FLAG, sharingLines, staysBehindLines } from "./account-conversation-sharing.mjs";
import { accountFolderEntries, OWN_ENTRY_CHECKS } from "./contracts/account-preparation-check.mjs";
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
    "The new process does not take over background work the session started (shells, subagents or workflows), " +
    "and a script among it may run on by itself, so let it finish before you apply, or add --when-idle to switch as soon as it is idle.",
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

const isOccupiedFolderRefusal = (report) =>
  Boolean(report.blockedFolder || report.occupiedFolder) ||
  OWN_ENTRY_CHECKS.includes(report.error?.reasonCheck) ||
  Boolean(accountFolderEntries(report.error?.message));

const occupiedFolderSteps = (report, reference) => {
  const steps = [];
  const alt = report.alternativeLabel ?? report.alternative;
  if (alt) {
    const args = report.execution === "not_requested"
      ? ["switch-account", "--account", alt]
      : ["switch-account", "--account", alt, "--confirm-restart"];
    steps.push(`Switch to ${alt}: ${runCommandLine(reference, ...args)}`);
  }
  const addArgs = ["accounts", "add", report.providerId,
    ...(reference.backendId ? ["--backend", reference.backendId] : [])];
  steps.push(`Sign in separately: ${dureCommandLine(addArgs)} --name <new-name>`);
  return steps;
};

function refusedSteps(report, reference, account) {
  if (report.supersededBy) return [];
  if (isOccupiedFolderRefusal(report)) return occupiedFolderSteps(report, reference);
  if (report.error?.remoteCode === "hmux_descriptor_unavailable") {
    return [`Check the Agent's runtime: ${runCommandLine(reference, "show")}`];
  }
  const retry = switchCommandLine(report, reference);
  if (report.waited?.backendUnanswered) return [`Once Dure's backend answers: ${retry}`];
  if (triesAgainAtOnce(report.error)) return keptSourceSteps(report.error, retry, account);
  const idle = `Retry once the session is idle: ${retry}`;
  if (report.asksOnce) return [idle,
    "--when-idle asked once: another switch is under way for this Agent, and none can wait beside it.",
    `To have this one wait, cancel that one first. Its preview: ${dureCommandLine(report.continuation.cancelPending)}`];
  if (report.whenIdle || report.waited) return [idle];
  const wait = switchCommandLine(report, reference, "--when-idle");
  return report.fromSelf ? [`To schedule this switch for when this turn ends: ${wait}`]
    : [idle, `Or wait and switch as soon as it is idle: ${wait}`];
}

/** What to run next, by state. The switch is named again while nothing was
 * admitted; only its exact command repeats one whose outcome is unknown. */
const NEXT_STEPS = {
  preview: (report, reference) => [`Apply: ${switchCommandLine(report, reference)}`,
    ...formatLastTurnFailure(report.lastTurnFailure, { ahead: true })],
  not_agreed: (report, reference) => [`Apply and agree: ${switchCommandLine(report, reference)}`],
  not_shared: (report, reference) => ["Nothing was stopped or switched.",
    `Once that is resolved: ${switchCommandLine(report, reference)}`],
  refused: refusedSteps,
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
    ...(report.waited ? WAITED[report.waited.outcome](report.waited) : []), ...leftWorkLines(report.leftWork, report.agreedProcesses),
    ...(report.restMade ? ["What else waited for the Agent was made as the command stopped waiting, since its session was idle."] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ` +
      namedMessage(report.error.message ?? "Account switch failed", reference)] : []),
    ...(report.runningAgentId ? [`Open: ${runCommandLine({ selector: report.runningAgentId,
      backendId: reference.backendId }, "open")} --space <space-id>`] : []),
    ...(NEXT_STEPS[report.state]?.(report, reference, account) ?? []),
  ], reference).join("\n");
}
