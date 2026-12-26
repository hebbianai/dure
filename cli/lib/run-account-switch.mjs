import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand, inspectRuntimeIntent, KEEP_CURRENT_LOGIN_CAPABILITY, readAgentRuntimeChangeOutcome,
  underWayMessage } from "./agent-runtime-command.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { scheduledUntold } from "./background-work-summary.mjs";
import { collectManagedRehostNamed } from "./managed-rehost-named.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { formatLastTurnFailure, landedTurnFailure, readLastTurnFailure } from "./last-turn-failure.mjs";
import { nativeTargetExited, readSourceSession } from "./managed-rehost-source-host.mjs";
import { readRegisteredAccountProfiles, registeredAccountLabel, registeredAccountUnavailableMessage,
  selectRegisteredAccount } from "./registered-account-profiles.mjs";
import { namedMessage, runCommandLine, sentence, withAgentId } from "./run-reference.mjs";
import { conversationHolderSteps, runRecoverySteps } from "./run-recovery.mjs";
import { serversStaying, serversStayingLine } from "./servers-staying.mjs";
import { agentExecutionProfile, agentRuntimeRepairTarget, agentRuntimeRestartableClosedSource, agentRuntimeSelectionChange,
  agentRuntimeSourceUnavailableReason, agentRuntimeTargetCheck, agentRuntimeTargetFailure,
  sameAgentExecutionProfile } from "./contracts/agent-runtime.mjs";
import { accountsToShare, SHARE_CONVERSATIONS_FLAG, sharingLines, sharingParked, sharingUnsupported,
  staysBehindLines } from "./account-conversation-sharing.mjs";
import { isSharingRefusal, SHARING_NOT_AGREED } from "./contracts/conversation-sharing-refusal.mjs";
import { CONVERSATION_WRITER_REASONS } from "./contracts/conversation-writer-reasons.mjs";
import { agentRunningConversation } from "./conversation-holders.mjs";
import { ownLoginFailure, preparationCheck } from "./contracts/agent-login-failures.mjs";
import { accountFolderSentence } from "./contracts/account-preparation-check.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { callerIsSource } from "./run-agent-selection.mjs";
import { WAIT_AGAIN, isSourceBusyRefusal, isSourceRetained, keptSourceSteps, ownLoginComesBack, refusalLabel,
  ownLoginPending, parkedCheckWords, retryWhileSourceBusy, targetCheckWords,
  withSourceBusyGuidance, withSwitchTargetGuidance } from "./runtime-source-busy.mjs";

/** What a local backend answers while an update replaces it: nothing, a
 * request that times out as the older one ends, or another generation. A
 * --when-idle wait goes on through these, and while resolving the backend
 * again says it is still switching (`retryable`, #2881). */
const BACKEND_TAKING_OVER = new Set(["backend_transport_unavailable", "backend_transport_timeout",
  "backend_transport_generation_mismatch", "local_backend_descriptor_changed"]);
const takingOver = (failure) => failure?.retryable === true || BACKEND_TAKING_OVER.has(failure?.code);

/** An admission still holds the source. Read its login and revision from
 * that exact intent, never from the target the Agent has yet to run. */
async function pendingAccountSwitch({ run, observation, backend, requestBackend }) {
  const target = agentRuntimeRepairTarget(observation, "admitted");
  if (!target || observation.deferredTarget || observation.agentId !== run.agentId ||
      observation.projectionContext?.agent?.providerId !== run.providerId || !observation.providerConversationRef) return;
  const { intent } = await inspectRuntimeIntent({ agentId: run.agentId, target, stage: observation.stage, backend, requestBackend });
  if (!intent || intent.workspaceMovePlan || intent.sourceInteractionProfile !== observation.targetInteractionProfile ||
      intent.targetInteractionProfile !== intent.sourceInteractionProfile ||
      !sameAgentExecutionProfile(intent.targetExecutionProfile, observation.targetExecutionProfile) ||
      !intent.sourceExecutionProfile || !intent.targetExecutionProfile ||
      !intent.sourceLaunchSelection || !intent.targetLaunchSelection ||
      ["model", "effort", "permissionMode"].some((key) => intent.sourceLaunchSelection[key] !== intent.targetLaunchSelection[key]) ||
      sameAgentExecutionProfile(intent.sourceExecutionProfile, intent.targetExecutionProfile)) return;
  return intent;
}

/** Keep confirmation tied to the observed switch, even when another switch
 * would have the same source revision. No restart, sharing or idle wait. */
async function keepCurrentLogin({ base, pending, stay, cancels, account, accountLabel,
  credentialGeneration, target, confirmRestart, backend, requestBackend }) {
  const status = statusCommand(base.agentId, backend);
  // Only a backend that says it keeps the login gets the request; the
  // pending switch stays as it is on any other.
  if (!backend.profile?.expected?.capabilities?.includes(KEEP_CURRENT_LOGIN_CAPABILITY)) {
    return { ...base, account, ...(accountLabel ? { accountLabel } : {}), ok: false, continuation: { status },
      error: { code: "backend_transport_profile_capability_missing", message: `Backend ${backend.profile?.id} is too old ` +
        `to keep the current login while a switch waits. ${backendUpdateAdvice(backend.profile)}. ` +
        `The switch to ${cancels} is still pending.` } };
  }
  const kept = { ...base, account, ...(accountLabel ? { accountLabel } : {}), cancels, ok: true };
  if (!stay) {
    const start = ["runs", "switch-account", base.agentId, "--account", account,
      "--expected-operation-id", pending.operationId, "--expected-revision", String(pending.journalRevision),
      "--backend", backend.profile.id];
    return { ...kept, state: "preview", continuation: { start, status },
      ...(confirmRestart ? { ok: false, error: { code: "account_switch_source_unavailable",
        message: `The switch to ${cancels} is still pending. Use the Apply command to stay on this login.` } } : {}) };
  }
  const report = await collectAgentRuntimeCommand({
    args: ["switch", base.agentId, target], account, credentialGeneration,
    expectedRevision: pending.sourceSelectionRevision, expectedOperationId: stay.operationId, expectedJournalRevision: stay.journalRevision,
    resolveBackend: async () => backend, requestBackend,
  });
  if (!report.ok) return { ...base, ok: false, execution: "unconfirmed", error: report.error, continuation: { status } };
  const receipt = report.result.receipt;
  if (receipt.providerId !== base.providerId || receipt.providerConversationRef !== base.conversationId) {
    return { ...base, ok: false, execution: "unconfirmed", continuation: { status },
      error: { code: "account_switch_receipt_mismatch", message: "Dure couldn't confirm that the Agent kept the same conversation. " +
        `See where it stands with ${runCommandLine({ selector: base.agentId, backendId: backend.profile.id }, "show")}.` } };
  }
  return { ...kept, state: "unchanged", execution: "completed", result: report.result, continuation: { status } };
}

/** Prepare an exact invocation of the existing UI/backend transition for the
 * registered account an ID or name selects. This
 * adapter owns no credential registry; `native` reaches the local Hmux only to
 * restart a target that exited as it started. With `whenIdle` (the options
 * of retryWhileSourceBusy, plus `onWaiting`, `environment` and
 * `resolveBackend`) an Apply refused because the source is busy is sent again
 * until the backend answers otherwise, and `onWaiting` hears each new reason
 * it waits on, as the event formatAccountSwitchWaiting prints. A local backend
 * that an update replaces meanwhile is resolved again, and the wait goes on
 * with the one that takes over. With `onlyIfEnded` the backend refuses a
 * source that still runs, idle or not. `shareConversations` is the person's
 * agreement to what the preview's `sharesConversations` says. */
export async function collectRunAccountSwitch({
  run, observation, account: requested, confirmRestart, backend, requestBackend, native = {}, whenIdle,
  onlyIfEnded = false, shareConversations = false, stay,
}) {
  // A stopped close is restarted from its retained source with the selected
  // account; the backend resumes that source's conversation, as in the app.
  const closed = agentRuntimeRestartableClosedSource(observation);
  const pending = onlyIfEnded ? undefined : await pendingAccountSwitch({ run, observation, backend, requestBackend });
  const source = observation.state === "stable" ? observation.receipt : undefined;
  const sourceProfile = pending?.sourceExecutionProfile ?? (closed ?? source)?.executionProfile;
  const mode = pending?.sourceInteractionProfile ?? closed?.interactionProfile ?? source?.authority?.interactionProfile;
  const sourceRevision = pending?.sourceSelectionRevision ?? closed?.selectionRevision ?? source?.selectionRevision;
  // What Apply restarts: a stable source's provider process, which takes the
  // background work it started with it, or a stopped close's retained source.
  const sourceState = closed ? "stopped" : (source || pending) ? "running" : undefined;
  // A backend that never asked this Agent's Host recorded no conversation. The
  // switch asks it, and the running session says here which one that will be.
  const recorded = pending ? observation.providerConversationRef
    : source?.providerConversationRef ?? await runningConversation({ source, backend, native });
  const base = { agentId: run.agentId, providerId: run.providerId, account: requested,
    conversationId: closed ? null : recorded, execution: "not_requested",
    ...(sourceState ? { source: sourceState } : {}) };
  const failure = (code, message) => ({ ...base, ok: false, error: { code, message } });
  const stale = () => failure("account_switch_source_unavailable",
    "The pending switch changed since the preview. Run the same command again to see what it does now.\n" +
    `Preview: ${runCommandLine({ selector: run.agentId, backendId: backend.profile.id }, "switch-account", "--account", requested)}`);
  if (stay && (!pending || stay.operationId !== pending.operationId || stay.journalRevision !== pending.journalRevision)) {
    return stale();
  }
  if (closed ? observation.projectionContext?.agent?.providerId !== run.providerId
    : (!pending && source?.providerId !== run.providerId) ||
      !["native_cli", "structured_protocol"].includes(mode) ||
      typeof recorded !== "string" || !recorded.trim()) {
    return failure("account_switch_source_unavailable", observation.state === "stable"
      ? "Account switching requires an exact provider conversation, and this runtime has none to preserve."
      : `Account switching requires a stable or stopped runtime. ${agentRuntimeSourceUnavailableReason(observation)}`);
  }
  let profile;
  let accountLabel;
  // Moving to the provider's own login names no account, but may change the
  // one the Agent leaves.
  const profiles = requested === "default" && !PROVIDERS[run.providerId]?.accountsThroughDure ? []
    : await readRegisteredAccountProfiles({ providerId: run.providerId, backend, requestBackend });
  if (!profiles) {
    return failure("account_switch_profiles_invalid", "The backend returned invalid credential profile handles.");
  }
  if (requested !== "default") {
    profile = selectRegisteredAccount(profiles, requested);
    if (!profile) {
      return failure("account_switch_account_unavailable", registeredAccountUnavailableMessage({
        providerId: run.providerId, account: requested, profiles, backendId: backend.profile.id }));
    }
    accountLabel = registeredAccountLabel(profiles, profile);
  }
  const account = profile?.referenceId ?? requested;
  const credentialGeneration = profile?.credentialGeneration;
  const selected = agentExecutionProfile(account, credentialGeneration);
  const replaces = pending && !sameAgentExecutionProfile(pending.targetExecutionProfile, selected)
    ? pending.targetExecutionProfile.reference_id ?? "default" : undefined;
  const keeping = pending && sameAgentExecutionProfile(sourceProfile, selected);
  if (stay && !keeping) return stale();
  const target = mode === "native_cli" ? "terminal" : "chat";
  if (keeping) return keepCurrentLogin({ base, pending, stay, cancels: replaces, account, accountLabel,
    credentialGeneration, target, confirmRestart, backend, requestBackend });
  // The backend keeps a running source already on this login as it is, so
  // the preview offers no Apply; an apply reports the backend's own answer.
  const unchanged = { ...base, account, ...(accountLabel ? { accountLabel } : {}), ok: true,
    state: "unchanged", execution: "not_needed", continuation: { resume: resumeCommand(run.agentId, backend),
      status: statusCommand(run.agentId, backend) } };
  if (!confirmRestart && !closed &&
      sameAgentExecutionProfile(sourceProfile, selected)) {
    return unchanged;
  }
  const unsupported = sharingUnsupported({ providerId: run.providerId, profiles, backend });
  if (unsupported) return failure(unsupported.code, unsupported.message);
  // Read before the switch, which makes it a login an Agent ran on.
  const accountAgentRan = profile?.agentRan;
  const sharesConversations = accountsToShare({ profiles, target: account,
    sourceAccount: sourceProfile && (sourceProfile.reference_id ?? null),
    labelOf: (one) => registeredAccountLabel(profiles, one) });
  // A provider's one-time notices are dialogs in its terminal.
  const firstAgent = target === "terminal" && typeof accountAgentRan === "boolean" ? { accountAgentRan } : {};
  // Whether recovery may move the Agent off the account, while it switches any.
  const listing = typeof profile?.recoveryListed === "boolean" ? { recoveryListed: profile.recoveryListed } : {};
  // The exact command of one switch request; only it repeats that request.
  const request = (id) => {
    const start = ["runtime", "switch", run.agentId, target, "--account", account,
      ...(credentialGeneration ? ["--credential-generation", credentialGeneration] : []),
      "--expected-revision", String(sourceRevision), ...(onlyIfEnded ? ["--only-if-ended"] : []),
      ...(sharesConversations.length ? [SHARE_CONVERSATIONS_FLAG] : []),
      "--idempotency-key", id, "--backend", backend.profile.id, "--json"];
    return { requestId: id, start, retry: [...start] };
  };
  let requestId = randomUUID();
  const left = sourceProfile?.reference_id;
  const names = await serversStaying({ providerId: run.providerId, from: left,
    to: profile?.referenceId, backend, requestBackend });
  const leftProfile = profiles.find(({ referenceId }) => referenceId === left);
  const staying = names ? { serversStaying: { names,
    account: leftProfile ? registeredAccountLabel(profiles, leftProfile) : left } } : {};
  const prepared = { ...base, account, ...(replaces ? { replaces } : {}), ...(accountLabel ? { accountLabel } : {}), ...firstAgent, ...listing, ...staying,
    target, ...(sharesConversations.length ? { sharesConversations } : {}), ok: true, state: "preview", continuation: {
    ...request(requestId),
    status: statusCommand(run.agentId, backend),
  } };
  if (confirmRestart && sharesConversations.length && !shareConversations) {
    return { ...prepared, ok: false, state: "not_agreed", execution: "refused", error: { code: SHARING_NOT_AGREED,
      message: `Nothing was stopped or switched. --confirm-restart does not agree to this; ${SHARE_CONVERSATIONS_FLAG} does.` } };
  }
  // What the switch leaves undone. While it waits for a running source, that
  // is the turn that ended last, so it is read again before each later try.
  const failedTurn = async () => {
    const lastTurnFailure = await readLastTurnFailure({ agentId: run.agentId, interactionProfile: mode, observation,
      backend, requestBackend, signal: whenIdle?.signal });
    return lastTurnFailure ? { lastTurnFailure } : {};
  };
  let undone = await failedTurn();
  if (!confirmRestart) return { ...prepared, ...undone };
  if (whenIdle && await callerIsSource(observation, { environment: whenIdle.environment, backend, requestBackend })) {
    return failure("account_switch_waits_for_itself", `This command runs inside ${run.agentId}, which cannot ` +
      "become idle while the command waits for it. Nothing was stopped or switched. Run the same command from another terminal.");
  }
  // The conversation the switch keeps. A running source goes on while the
  // command waits: its Host may follow a successor conversation (Claude's
  // /clear), which a refused try records on its binding, and something else
  // may change its runtime. So before each later try the runtime is read
  // again, and the try goes only to the selection it shows.
  let conversation = recorded;
  const send = async () => {
    const report = await collectAgentRuntimeCommand({
      args: ["switch", run.agentId, target], account, credentialGeneration,
      expectedRevision: sourceRevision, requestId, onlyIfEnded,
      shareConversations: sharesConversations.length > 0, agreementChecked: true,
      resolveBackend: async () => backend, requestBackend,
    });
    // A kept source ended this request and changed nothing: a later try
    // is a new request.
    if (isSourceRetained(report.error)) requestId = randomUUID();
    return report;
  };
  // A report for a try that sent nothing; it ends the wait as refused.
  const unsent = (error) => ({ ok: false, unsent: true, error });
  // While the source is looked at again, nothing is applied. So when an
  // update replaces the local backend meanwhile (none answers for a moment,
  // or an older one is still ending, then the one that took over answers
  // under its own generation), the wait resolves it again, as one that takes
  // changes, and goes on with it until it runs out, saying so once (#2881).
  // What can't clear by itself, such as a CLI older than that backend, ends
  // the wait. An Apply that was sent is never sent again: its answer ends it.
  let unanswered;
  const observeSource = async () => {
    const current = await collectAgentRuntimeCommand({ args: ["get", run.agentId],
      resolveBackend: async () => backend, requestBackend });
    if (!current.ok && whenIdle.resolveBackend && backend.profile.transport?.kind === "local" &&
        takingOver(current.error)) {
      const next = await whenIdle.resolveBackend().catch((error) => ({ error }));
      const failure = next?.error ? backendRequestFailure(next.error, backend.profile) : undefined;
      // Another backend selected now is no take-over: the person picks.
      if (failure ? !takingOver(failure) : next?.profile?.id !== backend.profile.id) {
        unanswered = undefined;
        return unsent(failure ?? current.error);
      }
      if (!unanswered) whenIdle.onWaiting?.({ schemaVersion: 1, kind: "dure.runs.switch_account.waiting",
        agentId: run.agentId, account, ...(accountLabel ? { accountLabel } : {}), error: { ...current.error,
          message: "The backend was replaced or did not answer, as when Dure updates. Nothing was switched; " +
            "the command goes on with the backend that takes over." } });
      unanswered = failure ?? current.error;
      if (!failure) backend = next;
      return WAIT_AGAIN;
    }
    unanswered = undefined;
    if (!current.ok) return unsent(current.error);
    if (pending && current.result.state === "transitioning" && current.result.stage === "admitted" &&
        current.result.operationId === pending.operationId && current.result.journalRevision === pending.journalRevision) {
      undone = await failedTurn();
      return undefined;
    }
    const latest = current.result.state === "stable" ? current.result.receipt : undefined;
    if (latest?.selectionRevision !== sourceRevision || typeof latest.providerConversationRef !== "string" ||
        !latest.providerConversationRef.trim()) {
      return unsent({ code: "account_switch_source_changed", message: "This Agent's runtime changed while the " +
        "command waited (another switch, a resume or automatic recovery), so it sent nothing more." });
    }
    conversation = latest.providerConversationRef;
    undone = await failedTurn();
    return undefined;
  };
  const tried = whenIdle ? await retryWhileSourceBusy(send, {
    ...whenIdle, beforeRetry: closed ? undefined : observeSource, onBusy: (error) => whenIdle.onWaiting?.({ schemaVersion: 1, kind: "dure.runs.switch_account.waiting",
      agentId: run.agentId, account, ...(accountLabel ? { accountLabel } : {}),
      error: withSourceBusyGuidance(error, run.providerId, mode, "wait") }),
  }) : { report: await send() };
  // A wait that ended while the backend did not answer ends with that.
  const waited = unanswered && tried.waited ? { ...tried.waited, backendUnanswered: true } : tried.waited;
  const report = (unanswered ? unsent(unanswered) : tried.report) ??
    unsent({ code: "account_switch_interrupted",
      message: "Interrupted before the switch was sent. Nothing was stopped or switched." });
  const applied = { ...prepared, ...undone, ...(waited ? { waited } : {}),
    continuation: { ...prepared.continuation, ...request(requestId) } };
  // A busy source or a kept one changed nothing, so the switch can be named
  // again (#2662).
  if (report.unsent || isSourceBusyRefusal(report.error) || isSourceRetained(report.error)) {
    const error = withSwitchTargetGuidance(report.error, accountLabel ?? account) ??
      withSourceBusyGuidance(report.error, run.providerId, mode);
    const holder = await writerNow({ run, sourceRevision, error: report.error, backend, requestBackend, native })
      .catch(() => undefined);
    return { ...applied, ok: false, state: "refused", execution: "refused", ...(holder ? {
      runningAgentId: holder, error: { ...error, message: `${error.message} Agent ${holder} runs this conversation ` +
        "now. Open that Agent, below, to continue the conversation there." } } : { error }) };
  }
  // Asked only for an ended source, the backend found none and stopped nothing.
  if (report.error?.remoteCode === "agent_runtime_source_not_ended") {
    return { ...applied, ok: false, state: "refused", execution: "refused", error: { ...report.error,
      message: `The backend did not find ${run.agentId}'s session ended, so nothing was stopped or switched.` } };
  }
  // Refused before anything stopped: an account can't share its
  // conversations now, or the backend knows of one this command did not.
  if (isSharingRefusal(report.error?.remoteCode)) {
    return { ...applied, ok: false, state: "not_shared", execution: "refused", error: report.error };
  }
  // A target that did not start parks the switch for repair: its source is
  // stopped and nothing runs until resume restarts the Agent as it was.
  const parked = (error) => {
    // What to fix in the new account's folder, when the backend names the
    // check its login failed (#3845) and this client words it (#2662). Its
    // words take the codes' place, which stay in --json.
    const fix = error.targetCheck ? `${parkedCheckWords(error.targetCheck, accountLabel ?? account)} ` : "";
    const reason = error.targetFailure && !fix ? ` (${error.targetFailure})` : "";
    return { ...applied, ok: false, state: "exited", execution: "failed",
      error: { ...error, message: (sharingParked(error.targetFailure)
        ? `The old session stopped, but the accounts could not share the conversation${reason}, so nothing is running now. `
        : `The provider didn't start on the new account${reason}, so nothing is running now. ${fix}`) +
        "Resume restarts this Agent on its previous account with the same conversation; switch again once it runs." },
      continuation: { ...applied.continuation, resume: resumeCommand(run.agentId, backend) } };
  };
  if (report.error?.remoteCode === "agent_runtime_repair_required") return parked(report.error);
  const stopUnconfirmed = underWayMessage(report.error, "switch");
  if (stopUnconfirmed) {
    return { ...applied, ok: false, state: "waiting", execution: "admitted",
      error: { ...report.error, message: stopUnconfirmed } };
  }
  let answered = report;
  if (!report.ok) {
    // An answer that leaves open whether the backend admitted the switch, as
    // for a login it refused, which a newer backend does before admitting the
    // switch and an older one after: the Agent's runtime tells (#2662, #2877).
    const { outcome, observed } = await readAgentRuntimeChangeOutcome(report.error, {
      agentId: run.agentId, backend, requestBackend,
      ...agentRuntimeSelectionChange({ sourceRevision, interactionProfile: mode, executionProfile: selected }),
    });
    const failure = ownLoginFailure(report.error.remoteCode);
    const login = TARGET_LOGIN[failure] && `The login of ${accountLabel ?? account} ${TARGET_LOGIN[failure]}`;
    const refused = (message) => ({ ...applied, ok: false, state: "refused", execution: "refused",
      error: { ...report.error, message } });
    // The account folder's own entries the backend names, said as a start
    // says them, with what to do. The backend names them only when it refuses
    // the login before admitting the switch, so this switch changed nothing,
    // whatever the read after it shows (#2733).
    const folder = failure === "managed_provider_credential_unavailable" &&
      accountFolderSentence({ code: report.error.remoteCode, message: report.error.message });
    // Any other check of that folder the refusal names beside its code, with
    // what fixes it, which comes before admission as those entries do (#2662).
    const check = failure === "managed_provider_credential_unavailable" && preparationCheck(report.error.reasonCheck);
    const folderRefusal = folder ? `${login}. ${folder} Nothing was stopped or switched.`
      : check ? `${targetCheckWords(`The login of ${accountLabel ?? account}`, check)} Nothing was stopped or switched.`
      : undefined;
    if (outcome === "not_changed") {
      return refused(folderRefusal || (login ? `${login}, so nothing was stopped or switched.`
        : `${sentence(report.error.message)} Nothing was stopped or switched.`));
    }
    // Only a login that comes back lets an admitted switch finish by itself,
    // once the check its account's folder failed passes, when the backend
    // names that check. It names one only for a switch it admitted, so a
    // read that failed takes its word (#2662).
    const pending = ownLoginPending(report.error);
    if ((outcome === "under_way" || (pending && !observed)) && ownLoginComesBack(report.error)) {
      return { ...applied, ok: false, state: "waiting", execution: "admitted", error: { ...report.error,
        message: pending ? `The switch to ${accountLabel ?? account} is under way. It finishes once ${pending}`
          : `${login} yet. The switch is under way: Dure finishes it on its own once that is resolved.` } };
    }
    // A lost answer read back as parked: the runtime names why, for this
    // switch's own target only.
    if (outcome === "repair_required") {
      const targetFailure = agentRuntimeTargetFailure(observed);
      const targetCheck = observed?.targetExecutionProfile?.reference_id === account
        ? agentRuntimeTargetCheck(observed) : undefined;
      return parked({ ...report.error, ...(targetFailure && { targetFailure }), ...(targetCheck && { targetCheck }) });
    }
    // Still driven for no login of its own: it isn't unconfirmed (#2662).
    const underWay = !folderRefusal && underWayMessage(report.error, "switch", outcome);
    if (underWay) {
      return { ...applied, ok: false, state: "waiting", execution: "admitted", error: { ...report.error, message: underWay } };
    }
    if (outcome !== "completed") {
      return folderRefusal ? refused(folderRefusal)
        : { ...applied, ok: false, state: "unconfirmed", execution: "unconfirmed", error: report.error };
    }
    // Done meanwhile: its receipt gets the same checks and follow-up as an
    // answered switch's.
    answered = { ok: true, result: { schemaVersion: 1, receipt: observed.receipt } };
  }
  const receipt = answered.result.receipt;
  // The backend binds a stopped source's successor to that source's
  // conversation; the CLI cannot observe it before the restart.
  if (receipt.providerId !== run.providerId || (closed
    ? receipt.selectionRevision <= sourceRevision
    : receipt.providerConversationRef !== conversation)) {
    return { ...applied, ok: false, state: "unconfirmed", execution: "unconfirmed",
      error: { code: "account_switch_receipt_mismatch", message: "Inspect the retained status command; the requested conversation was not confirmed." } };
  }
  // Every switch selects a new revision; the backend answers a source it
  // kept, because it already used this login, with that source's revision.
  if (!closed && receipt.selectionRevision === sourceRevision) {
    return { ...unchanged, ...(waited ? { waited } : {}), result: answered.result };
  }
  const completed = { ...applied, state: "completed", execution: "completed",
    conversationId: receipt.providerConversationRef ?? null, result: answered.result };
  // The backend commits a Terminal target whose provider exited as it started,
  // so recovery can resume it; without an app nothing else would. Restart it
  // once through the same recovery as runs resume --confirm-restart. Only the
  // local Hmux can show that exit.
  if (target !== "terminal" || backend.profile.transport?.kind !== "local" ||
      !await nativeTargetExited({ receipt, command: native.command, run: native.run })) {
    return { ...completed, ...landedTurnFailure(undone, receipt, { agentId: run.agentId, backend }) };
  }
  // A restarted target was not told to continue, so the command that does
  // is named as before.
  const restart = await collectManagedRehostNamed({
    opts: { rest: ["rehost", run.agentId], confirmRestart: true }, agentId: run.agentId,
    resolveBackend: async () => backend, requestBackend, ...native,
  });
  // A provider that cannot start on this account exits again; never call that running.
  const exitedAgain = restart.ok && await nativeTargetExited({
    receipt: restart.publicationResult?.receipt, command: native.command, run: native.run });
  const error = exitedAgain ? { code: "account_switch_target_exited",
    message: "The provider exited again as it started on the new account. Check that account's sign-in in Dure's account settings, then resume." }
    : restart.error;
  return { ...completed, ok: restart.ok && !exitedAgain, targetExited: true, restart,
    ...(restart.ok && !exitedAgain ? {} : { state: restart.state === "running" ? "running" : "exited", error,
      continuation: { ...completed.continuation, ...(restart.writer ? {} : { resume: resumeCommand(run.agentId, backend) }) } }) };
}

/** The one Agent that runs here, on this computer, the conversation another
 * session's claim kept `run`'s session for, or undefined (#2880). The
 * conversation is read again first: admitting the try recorded on the binding
 * the successor its Host follows, which is the one the switch resumed. A
 * runtime another change replaced since names nobody. Only Hmux on this
 * computer says which sessions run a conversation. */
async function writerNow({ run, sourceRevision, error, backend, requestBackend, native }) {
  if (!isSourceRetained(error) || !CONVERSATION_WRITER_REASONS.includes(error.reasonCode) ||
      backend.profile.transport?.kind !== "local") return undefined;
  const current = await collectAgentRuntimeCommand({ args: ["get", run.agentId],
    resolveBackend: async () => backend, requestBackend });
  const latest = current.ok && current.result.state === "stable" ? current.result.receipt : undefined;
  const conversationId = latest?.selectionRevision === sourceRevision ? latest.providerConversationRef : undefined;
  if (typeof conversationId !== "string" || !conversationId.trim()) return undefined;
  return agentRunningConversation({ providerId: run.providerId, conversationId, backend, requestBackend, native,
    except: run.agentId });
}

/** The conversation a running terminal session on this computer names. */
async function runningConversation({ source, backend, native }) {
  const terminal = source?.authority?.interactionProfile === "native_cli" ? source.authority.authority : undefined;
  if (!terminal || !native.command || backend.profile.transport?.kind !== "local") return undefined;
  const session = await readSourceSession({ ...native, sessionId: terminal.binding.sessionId, workspaceId: terminal.runtimeWorkspaceId });
  return session?.health === "healthy" && session.host_instance_id === terminal.hostInstanceId &&
    session.terminal_epoch === terminal.terminalEpoch ? session.providerConversationIdentity?.conversation_id : undefined;
}

const resumeCommand = (agentId, backend) =>
  ["runs", "resume", agentId, "--confirm-restart", "--backend", backend.profile.id, "--json"];
const statusCommand = (agentId, backend) => ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"];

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

/** Why the backend refused the login of the account a switch names, by the
 * failure it gives. Naming the account again reads its login anew. */
const TARGET_LOGIN = {
  managed_provider_credential_unavailable: "can't be used on this backend",
  managed_provider_credential_stale: "was registered again after this command read it",
};

/** Whether a refused switch can be tried again at once rather than once the
 * session is idle: a kept session's refusal and a refused login don't wait
 * on the session (#2662). */
const triesAgainAtOnce = (error) => (isSourceRetained(error) && !isSourceBusyRefusal(error)) ||
  Boolean(ownLoginFailure(error?.remoteCode));

/** What to run next, by state. The switch is named again while nothing was
 * admitted; only its exact command repeats one whose outcome is unknown. */
const NEXT_STEPS = {
  preview: (report, reference, account) => [`Apply: ${switchCommandLine(reference, account, ...sharingFlag(report))}`,
    ...formatLastTurnFailure(report.lastTurnFailure, { ahead: true })],
  not_agreed: (report, reference, account) => [
    `Apply and agree: ${switchCommandLine(reference, account, ...sharingFlag(report))}`],
  not_shared: (report, reference, account) => ["Nothing was stopped or switched.",
    `Once that is resolved: ${switchCommandLine(reference, account, ...sharingFlag(report))}`],
  refused: (report, reference, account) => report.waited?.backendUnanswered
    ? [`Once Dure's backend answers: ${switchCommandLine(reference, account, ...sharingFlag(report), "--when-idle")}`]
    : triesAgainAtOnce(report.error)
      ? keptSourceSteps(report.error, switchCommandLine(reference, account, ...sharingFlag(report)),
        report.accountLabel ?? account)
      : [`Retry once the session is idle: ${switchCommandLine(reference, account, ...sharingFlag(report))}`,
        `Or wait and switch as soon as it is idle: ${switchCommandLine(reference, account, ...sharingFlag(report),
          "--when-idle")}`],
  waiting: (report) => [`Status: ${dureCommandLine(report.continuation.status)}`,
    "Running the switch again is not needed.",
    ...formatLastTurnFailure(report.lastTurnFailure, { ahead: true })],
  unconfirmed: (report, reference) => [
    `Status: ${runCommandLine(reference, "show")}`,
    `Retry: ${dureCommandLine(report.continuation.retry)}`,
    "The switch may have happened. Only this exact retry is safe to repeat; do not switch by name again.",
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

const sharingFlag = ({ sharesConversations }) => sharesConversations ? [SHARE_CONVERSATIONS_FLAG] : [];
const switchCommandLine = (reference, account, ...options) =>
  runCommandLine(reference, "switch-account", "--account", account, "--confirm-restart", ...options);

/** How a --when-idle wait ended, by `report.waited.outcome`; an Apply the
 * backend admitted at once waited for nothing. */
const WAITED = {
  answered: ({ waitedMs, tries }) => tries > 1 ? [`Waited ${formatDuration(waitedMs)} while the session was busy.`] : [],
  timed_out: ({ waitedMs, backendUnanswered }) => [`Waited ${formatDuration(waitedMs)}, and ` +
    `${backendUnanswered ? "Dure's backend did not answer" : "the session was still not idle"}.`],
  interrupted: ({ waitedMs }) => [`Stopped waiting after ${formatDuration(waitedMs)}.`],
};

/** What --when-idle prints while it waits, for each reason it waits on: that
 * reason and the work the refusal names. `--json` prints the event itself. */
export function formatAccountSwitchWaiting(event, reference) {
  return [`${reference.name}: waiting to switch to account ${event.accountLabel ?? event.account} until the session is idle`,
    `${refusalLabel(event.error)}: ${namedMessage(event.error.message, reference)}`].join("\n");
}

export function formatRunAccountSwitch(report, reference) {
  const account = report.accountLabel ?? report.account;
  if (report.cancels) {
    const preview = report.state === "preview";
    return withAgentId([
      `${reference.name}: account ${account} (${report.state})`,
      ...(report.error ? [report.error.message] : []),
      preview ? `This cancels the pending switch to ${report.cancels}. The Agent stays on ${account} and doesn't restart.`
        : `Canceled the pending switch to ${report.cancels}. The Agent stayed on ${account} without restarting.`,
      ...(preview ? [`Apply: ${dureCommandLine(report.continuation.start)}`] : []),
    ], reference).join("\n");
  }
  return withAgentId([
    `${reference.name}: account ${account} (${report.state ?? "unavailable"})`,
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
    ...(report.error ? [`${refusalLabel(report.error)}: ` +
      namedMessage(report.error.message ?? "Account switch failed", reference)] : []),
    ...(report.runningAgentId ? [`Open: ${runCommandLine({ selector: report.runningAgentId,
      backendId: reference.backendId }, "open")} --space <space-id>`] : []),
    ...(NEXT_STEPS[report.state]?.(report, reference, account) ?? []),
  ], reference).join("\n");
}
