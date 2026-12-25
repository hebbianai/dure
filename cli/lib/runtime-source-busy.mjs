import { setTimeout as sleep } from "node:timers/promises";
import { formatBackgroundWork } from "./background-work-summary.mjs";
import { isSourceBusyRefusal as isBusyRefusal } from "./contracts/agent-busy-reasons.mjs";
import {
  clearsBySwitchingAgain, OWN_LOGIN_WORDS, ownLoginFailure, ownLoginWords, pendingLoginWords, PREPARATION_CHECK_WORDS,
  resumeLoginFailure,
} from "./contracts/agent-login-failures.mjs";
import { runCommandLine } from "./run-reference.mjs";

/** Guidance for a busy source. The backend sends a typed `reasonCode`
 * naming its Host evidence and, when the provider's records show it, the
 * background work still running or scheduled; this CLI owns the copy. Its
 * keys are the backend's whole busy vocabulary (contracts/agent-busy-reasons).
 * `agent_runtime_source_busy` comes before admission: nothing was stopped or
 * switched, and the same exact command can be retried once the session is
 * idle, which retryWhileSourceBusy does for a command that waits. An idle-only
 * stop that finds the source busy keeps it as it was and answers
 * `agent_runtime_source_retained` with the same reasons (#2662): nothing
 * changed either, but that answer ends its request, so a retry is a new one. */
const REASONS = {
  agent_working: "The session reports work in progress: a running turn, or background shells, subagents or scheduled wakeups still running after the turn ended.",
  agent_background_work: "The session's turn ended, but background work it started (shells, subagents or scheduled wakeups) is still running.",
  agent_attention_required: "The session is waiting for an approval or an answer, or for what is open in its terminal to be closed.",
  agent_starting: "The session is still starting.",
  agent_state_unavailable: "The session has not reported that it is idle.",
  controller_input_pending: "The session has typed input that was not submitted.",
  agent_observation_changed: "The session changed after it was observed idle.",
  // A backend before #2662's limit rule waits out the limit for a restart;
  // a newer one restarts at once and tells the session what was dropped.
  agent_provider_limit: "The session stopped at its account's usage limit. A restart could lose a wakeup it " +
    "scheduled, which can't be seen while it is at the limit, so it restarts only after its next turn.",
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

/** The backend kept the source as it was: its stop refused, so nothing was
 * stopped or switched. That answer ends its request, which the same
 * idempotency key only repeats, so a retry is a new request (#2662). */
export function isSourceRetained(error) {
  return (error?.remoteCode ?? error?.code) === "agent_runtime_source_retained";
}

/** A refusal because the source is busy: before admission, or from the
 * idle-only stop, which then names the same reasons. */
export function isSourceBusyRefusal(error) {
  return isBusyRefusal(error?.remoteCode ?? error?.code, error?.reasonCode);
}

/** A kept source's answer ended its request: an idempotency key or move
 * plan only repeats it. */
const AS_NEW_REQUEST = "as a new request: repeating this one only repeats this answer.";

/** What the person can do about a busy source: run the same command again
 * later, or, while the command itself waits, go on sooner. */
const NEXT_STEPS = {
  retry: "Wait for that work to finish, or finish, answer or stop it inside the session, then run the same command again.",
  renew: `Wait for that work to finish, or finish, answer or stop it inside the session, then make the change again ${AS_NEW_REQUEST}`,
  wait: "This command tries again until the session is idle. To go on sooner, finish, answer or stop that work " +
    "inside the session; Ctrl-C stops waiting.",
  // A project move whose plan that work ended.
  preview: "Wait for that work to finish, or finish, answer or stop it inside the session, then preview the move again.",
};

/** What a kept source that wasn't busy says; its label names the cause. */
const SOURCE_KEPT = "The session could not be stopped safely, so it was kept as it was. Nothing was stopped or changed. " +
  `Make the change again ${AS_NEW_REQUEST}`;

/** Why the session's own login can't be used, by the backend's code; its
 * keys are the list in contracts/agent-login-failures. A stop that needed
 * that login kept the session: a switch to another login stops it without
 * the login, unless the account's folder is gone, which holds the
 * conversation's history (#2662). */
const LOGIN_FAILURES = OWN_LOGIN_WORDS;
const LOGIN_KEPT = "The session was kept as it was, still running on that login. Nothing was stopped or changed. " +
  `Once that account can be used again, make the change again ${AS_NEW_REQUEST}`;

/** What helps a change refused because the session's own login can't be
 * used, by its failure: before anything stopped, or a Resume that started
 * nothing. A login registered again since the session started has no step
 * here: its account can be used, and only the session's login is old. */
const ONCE_USABLE = "Once that account can be used again, run the same command again.";
const OWN_LOGIN_NEXT = {
  managed_provider_credential_unavailable: ONCE_USABLE,
  codex_app_server_credential_unavailable: ONCE_USABLE,
};

/** Why a switch kept a session whose conversation another session holds,
 * by the backend's code; its keys are the list in
 * contracts/conversation-writer-reasons (#2880). */
const WRITER_HELD = {
  hmux_managed_conversation_writer_conflict: "Another session claimed this conversation, and Dure saw no sign " +
    "that it let it go. Only one session may write a conversation at a time.",
};
const WRITER_KEPT = "This session was kept running as it was. Nothing was stopped or changed. " +
  `Once the other session has ended, make the change again ${AS_NEW_REQUEST}`;

/** A session the backend is still bringing back keeps its state (#2662). */
const RECOVERING = "Dure is still bringing this session back, so it was kept as it was. Nothing was stopped or " +
  `changed. Once it runs again, make the change again ${AS_NEW_REQUEST}`;

/** What a kept source that wasn't busy says: why its login failed or who
 * holds its conversation, when that is the cause, that it is still being
 * brought back, else that it could not be stopped safely. A login failure
 * the backend says is another login's isn't the session's (#2662). */
const sourceKeptMessage = ({ reasonCode, reasonLogin }) => {
  if (reasonLogin === undefined && Object.hasOwn(LOGIN_FAILURES, reasonCode ?? "")) {
    return `${LOGIN_FAILURES[reasonCode]} ${LOGIN_KEPT}`;
  }
  if (Object.hasOwn(WRITER_HELD, reasonCode ?? "")) return `${WRITER_HELD[reasonCode]} ${WRITER_KEPT}`;
  if (reasonCode === "managed_provider_recovery_pending") return RECOVERING;
  return SOURCE_KEPT;
};

/** A source kept for a reason the backend says is the login a switch goes
 * to, not the session's own: Codex's codes are the same for both (#2662).
 * Older backends never say so. */
const keptForTarget = (error) => isSourceRetained(error) && error.reasonLogin === "target";

/** Why a switch to `account` kept its session when the check of that login
 * failed, and what that left as it was: a Codex Chat's switch asks Codex
 * about the login it switches to before it stops anything (#2662, #2816). */
const SWITCH_TARGET_WORDS = {
  codex_app_server_credential_unavailable: (account) => `“${account}” is signed out where the session runs, so ` +
    "the session stays on its current login and nothing was stopped or changed.",
  codex_app_server_credential_stale: (account) => "Where the session runs, Codex doesn't use the folder of " +
    `“${account}”, so nothing was stopped or changed.`,
};

/** A switch to `account` kept for that login, in its words; undefined for any
 * other error, which `withSourceBusyGuidance` words (#2662). */
export function withSwitchTargetGuidance(error, account) {
  const reason = keptForTarget(error) ? error.reasonCode ?? "" : "";
  return Object.hasOwn(SWITCH_TARGET_WORDS, reason)
    ? { ...error, message: SWITCH_TARGET_WORDS[reason](account) }
    : undefined;
}

/** When a change kept on its session's state goes again, by why it was kept
 * (#2662). A login added again since the session started is cleared by the
 * change itself, and any other kept source may go at once. */
const KEPT_UNTIL = {
  managed_provider_credential_unavailable: "Once that is fixed",
  codex_app_server_credential_unavailable: "Once that is fixed",
  managed_provider_recovery_pending: "Once Dure has brought the session back",
};

/** The steps after a change refused for its kept source: `again`, the same
 * change's command, once what kept the source is fixed. A Codex session on
 * another account's folder has none: a Resume leaves a running provider as it
 * is, and a stop on the same login keeps it. A switch kept for the login it
 * goes to, `account`, goes again once that account is signed in; one Codex
 * runs on another folder has none either: Dure can't move that folder
 * (#2662). */
export function keptSourceSteps(error, again, account) {
  const reason = isSourceRetained(error) ? error.reasonCode ?? "" : "";
  if (reason === "codex_app_server_credential_stale") return [];
  if (keptForTarget(error) && reason === "codex_app_server_credential_unavailable") {
    return [`Once “${account}” is signed in again: ${again}`];
  }
  const until = !keptForTarget(error) && Object.hasOwn(KEPT_UNTIL, reason) ? KEPT_UNTIL[reason] : "Try again";
  return [`${until}: ${again}`];
}

/** Replace the transport's generic text on a busy refusal or a kept source;
 * other errors pass. `interactionProfile` is the refused source's mode, when
 * the caller knows it; `next` names one of NEXT_STEPS; `known` says what a
 * busy refusal didn't do, for the change the caller asked: a switch unless
 * it says otherwise (#2662). */
export function withSourceBusyGuidance(error, providerId, interactionProfile, next = "retry",
  known = "Nothing was stopped or switched.") {
  if (isSourceBusyRefusal(error)) {
    return { ...error, message: sourceBusyMessage({ reasonCode: error.reasonCode, providerId,
      interactionProfile, backgroundWork: error.backgroundWork, known,
      next: next === "retry" && isSourceRetained(error) ? "renew" : next }) };
  }
  return isSourceRetained(error) ? { ...error, message: sourceKeptMessage(error) } : error;
}

/** Why a change that restarts the session on its own login was refused, when
 * that login can't be used, by the check of its account's folder that failed
 * when the refusal names one; undefined for any other error (#2662). */
export function ownLoginReason(error) {
  const failure = ownLoginFailure(error?.remoteCode ?? error?.code);
  return failure && ownLoginWords(failure, error.reasonCheck);
}

/** Why a parked change's new login, `who`, can't be used, by the check of
 * its account's folder that failed (`agentRuntimeTargetCheck`), and what
 * fixes it: one sentence, as a login refused before the change says it
 * (#2662). */
export const targetCheckWords = (who, check) =>
  `${who} can't be used on this backend: ${PREPARATION_CHECK_WORDS[check]}`;

/** The same for a parked change: the login of `account` for a switch to it,
 * else the session's own, as for a restart or a change of mode (#2662). */
export const parkedCheckWords = (check, account) => account === undefined
  ? ownLoginWords("managed_provider_credential_unavailable", check)
  : targetCheckWords(`The login of ${account}`, check);

/** What a change the backend already admitted waits on, when the login it
 * starts on failed a check of its account's folder: the end of "It finishes
 * once …", by the check the refusal names as `pendingCheck`. Undefined for
 * any other error, which reads as before (#2662). */
export function ownLoginPending(error) {
  return pendingLoginWords(ownLoginFailure(error?.remoteCode ?? error?.code), error?.pendingCheck);
}

/** A Resume the backend refused for the session's own login, in its words:
 * why, that nothing was restarted, and what helps. A login that can come
 * back takes the same step as any other change. A login registered again
 * stays old until the Agent is switched to its account again, which reads
 * that login anew; a Resume doesn't switch by itself, since what was added
 * under the account may be another account (#2662, #2877). That step is
 * `switchesAccountAgain`, whose command `resumeLoginSteps` prints. A Codex
 * session on another account folder has no step: a switch to the account it
 * names answers that nothing changed. Undefined for any other refusal, which
 * reads as before. */
export function withResumeLoginGuidance(error) {
  const failure = resumeLoginFailure(error?.reasonCode);
  if (!failure) return undefined;
  const again = clearsBySwitchingAgain(failure);
  const next = again ? ["Switch it to that account again to resume with it."]
    : Object.hasOwn(OWN_LOGIN_NEXT, failure) ? [OWN_LOGIN_NEXT[failure]] : [];
  return { ...error, message: [ownLoginWords(failure, error.reasonCheck), "Nothing was restarted.", ...next].join(" "),
    ...(again ? { switchesAccountAgain: true } : {}) };
}

/** The command a Resume refused for a login registered again names, for the
 * Agent `reference` selects on the backend the person chose. */
export const resumeLoginSteps = (error, reference) => error?.switchesAccountAgain
  ? [`Switch account: ${runCommandLine(reference, "switch-account", "--account", "ACCOUNT", "--confirm-restart")}`]
  : [];

/** Whether the login a change was refused for can come back, as
 * OWN_LOGIN_NEXT says: once its account can be used again, the same change
 * goes through, and one the backend already admitted finishes by itself. A
 * login registered again since stays old, so neither happens. Undefined for
 * a refusal of anything else (#2662). */
export function ownLoginComesBack(error) {
  const failure = ownLoginFailure(error?.remoteCode ?? error?.code);
  return failure && Object.hasOwn(OWN_LOGIN_NEXT, failure);
}

/** Replace the transport's generic text when a change that restarts the
 * session on its own login was refused because that login can't be used.
 * The check comes before the stop; `known` says what else the caller knows
 * didn't happen. Other errors pass (#2662). */
export function withOwnLoginGuidance(error, known = "Nothing was stopped.") {
  const reason = ownLoginReason(error);
  if (!reason) return error;
  const failure = ownLoginFailure(error.remoteCode ?? error.code);
  const next = Object.hasOwn(OWN_LOGIN_NEXT, failure) ? [OWN_LOGIN_NEXT[failure]] : [];
  return { ...error, message: [reason, known, ...next].join(" ") };
}

/** The Host holds a turn's limit until the session's next turn, not until
 * the limit resets: only a new turn shows whether a wakeup is pending. */
const AFTER_LIMIT = "Run the same command again after its next turn, which it takes when it continues after " +
  "the limit resets or when you message it.";

function sourceBusyMessage({ reasonCode, providerId, interactionProfile, backgroundWork, known, next }) {
  return [[
    REASONS[reasonCode] ?? "The session is busy or has unsent input.",
    known,
    reasonCode === "agent_provider_limit" ? AFTER_LIMIT : NEXT_STEPS[next],
    // Exiting and its background option exist only in Claude Code's terminal.
    ...(providerId === "claude" && interactionProfile !== "structured_protocol" &&
      BACKGROUND_REASONS.has(reasonCode) ? [
      "In Claude Code, exiting stops its background tasks, and \"Move to background and exit\" keeps the conversation running without a pane on the current account.",
    ] : []),
    ...(backgroundWork?.scheduled?.length
      ? [onlyScheduled(reasonCode, backgroundWork) ? SCHEDULED_GUIDANCE : SCHEDULED_BESIDE_RUNNING] : []),
  ].join(" "), ...(backgroundWork ? formatBackgroundWork(backgroundWork) : [])].join("\n");
}

/** Pauses between tries of a busy source, the last one repeating. Each
 * refused try reads the provider's records again, so they grow. */
const BUSY_RETRY_PAUSES_MS = [2_000, 5_000, 10_000, 15_000];

const pauseUnlessAborted = (ms, signal) => sleep(ms, undefined, { signal }).catch((error) => {
  if (error?.name !== "AbortError") throw error;
});

/** What a waiting command reports again when it changes: the reason, and how
 * much work the refusal names. */
const busyKey = (error) => JSON.stringify([error.reasonCode ?? null, error.backgroundWork?.counts ?? null,
  error.backgroundWork?.scheduled?.length ?? 0]);

/** What `beforeRetry` resolves to after a look that could not tell anything,
 * such as one the backend did not answer: the wait pauses again, without a
 * try. */
export const WAIT_AGAIN = Symbol("wait again");

/** Send one idle-only request again while its source is busy. A busy
 * refusal changed nothing. Before admission the backend marks it retry_same,
 * so `attempt()` may repeat the same request (its idempotency key and expected
 * revision); one from the stop ends its request, so `attempt()` sends a new
 * one with the same expected revision (isSourceRetained). It tries until
 * the backend gives any other answer, `timeoutMs` runs out or `signal` aborts.
 * `attempt` is never called once `signal` has aborted, so the report is absent
 * when that happened before the first try. After each pause, `beforeRetry()`
 * (when given) may end the wait with the report it resolves to, or pause again
 * without a try with WAIT_AGAIN. The backend's admission stays the only judge
 * of idle: nothing here reads the session or keeps state. `onBusy` hears the first refusal and each one whose reason or
 * amount of named work differs from the one before. Resolves to the last
 * report and how the wait ended: `answered`, `timed_out` or `interrupted`. */
export async function retryWhileSourceBusy(attempt, {
  timeoutMs, signal, onBusy = () => {}, beforeRetry, now = Date.now,
  pause = (ms) => pauseUnlessAborted(ms, signal),
}) {
  const startedAt = now();
  const waited = (outcome, tries) => ({ outcome, waitedMs: Math.max(0, now() - startedAt), tries });
  if (signal?.aborted) return { waited: waited("interrupted", 0) };
  let tries = 1;
  // A pause after a look that told nothing also lengthens the next one.
  let pauses = 0;
  let report = await attempt();
  let reported = null;
  while (isSourceBusyRefusal(report.error)) {
    if (busyKey(report.error) !== reported) {
      reported = busyKey(report.error);
      onBusy(report.error);
    }
    const remainingMs = timeoutMs - (now() - startedAt);
    if (signal?.aborted || remainingMs <= 0) {
      return { report, waited: waited(signal?.aborted ? "interrupted" : "timed_out", tries) };
    }
    pauses += 1;
    await pause(Math.min(BUSY_RETRY_PAUSES_MS[Math.min(pauses, BUSY_RETRY_PAUSES_MS.length) - 1], remainingMs));
    const ended = signal?.aborted ? undefined : await beforeRetry?.();
    if (ended === WAIT_AGAIN) continue;
    if (ended) return { report: ended, waited: waited("answered", tries) };
    if (signal?.aborted) continue;
    tries += 1;
    report = await attempt();
  }
  return { report, waited: waited("answered", tries) };
}
