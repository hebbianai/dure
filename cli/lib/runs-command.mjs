import { shutdownRefusal } from "./contracts/provider-catalog.mjs";
import { resolve as resolvePath } from "node:path";
import { parseArgs } from "node:util";
import { randomUUID } from "node:crypto";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { parseBatch, batchDuration, requestWakePolicy, supportsBatch } from "./inbox-wake-policy.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { switchAdmissionRequest } from "./backend-admission.mjs";
import { backendCapabilityUnsupported, backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1, isDureProviderConversationRefV1 } from "./contracts/protocol-identity.mjs";
import { CommandExit } from "./process-exit.mjs";
import { collectAgentRuntimeCommand, nativeRehostLines } from "./agent-runtime-command.mjs";
import { collectManagedRehostNamed, managedRecoveryExitCode } from "./managed-rehost-named.mjs";
import { collectManagedRehostPreview } from "./managed-rehost-preview.mjs";
import { appPresentsAgentRuntime, presentAgentRunRuntime, presentAgentRuntime } from "./run-presentation.mjs";
import { refuseSharingByAgent } from "./account-conversation-sharing.mjs";
import { collectRunAccountSwitch, formatRunAccountSwitch } from "./run-account-switch.mjs";
import { formatAccountSwitchWaiting, parseStopProcesses, validWorkIds } from "./account-switch-wait.mjs";
import { collectReview, formatReview, invalidReviewOptions } from "./run-review.mjs";
import { collectAgentProjectMove, formatAgentProjectMove } from "./agent-project-move-command.mjs";
import { createPreviewWait, previewTimeoutText } from "./agent-spawn-preview.mjs";
import { wholeProjectId } from "./project-selector.mjs";
import { collectAgentManager, collectAgentManagerChoice, formatAgentManager, formatAgentManagerChoice }
  from "./agent-manager-choice.mjs";
import { assertNoConversationProjectOptions } from "./conversation-project-options.mjs";
import { listRunRecords, resolveRunAgent, runtimeStateLabel, runtimeToActOn, withSelector } from "./run-agent-selection.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { collectConversationAgentResume, conversationAgentArgs, formatConversationAgentResume }
  from "./conversation-agent-resume.mjs";
import { agentRunningConversation, conversationHolders, earlierHolders, runningSessions } from "./conversation-holders.mjs";
import { collectRunConversationResume, formatRunConversationResume, newAgentNotice } from "./run-conversation-resume.mjs";
import { supportsReviews, followChecksLine, formatFollowChecks, requestFollowChecks, pullRequestCell, pullRequestLines, pullRequestObservationLines } from "./run-pull-requests.mjs";
import { CHILD_RESULT_NOTIFY_MODES, formatChildResultPolicy, formatFinalResponse, readFinalResponse,
  requestChildResultPolicy } from "./run-child-results.mjs";
import { formatKeepAwake, KEEP_AWAKE_SWITCHES, requestKeepAwake } from "./keep-awake.mjs";
import { formatRecoveryPin, RECOVERY_SWITCHES, requestRecoveryPin } from "./recovery-pin.mjs";
import { AGENT_LIFECYCLE_MODES, formatAgentLifecycle, formatRunLifecycleLine, requestAgentLifecycle } from "./agent-lifecycle.mjs";
import { firstPromptLines } from "./run-first-prompt.mjs";
import { cloudResumeRefusal, collectRunLaunch, formatLastStart, formatRunLaunch, noRuntimeReason, readRunReceipt } from "./run-launch.mjs";
import { formatTurnModel, readTurnModels } from "./agent-turn-model.mjs";
import { formatWaitingMessages, readWaitingMessages } from "./agent-waiting-messages.mjs";
import { formatRunRecovery } from "./run-recovery.mjs";
import { observeRunStatuses } from "./run-list-status.mjs";
import { formatAgentRename, requestAgentRename } from "./agent-name.mjs";
import { continuedMessage, exactRunRetry, formatSupersededRefusal, namedAgent, namedMessage, openHolder, runCommandLine, runReference, supersededMessage, withAgentId } from "./run-reference.mjs";
import { restingFor } from "./resting-agents.mjs";
import { shortIds } from "./short-id.mjs";
import { isPermissionOverride } from "./contracts/permission-resolution.mjs";
import { approvalRefusal, permissionNotice, permissionRefusal } from "./permission-override.mjs";
import { formatRunScopeSummary, readRunScope } from "./agent-scope.mjs";
import { collectRunScopeCommand, extractScopeArgs, formatRunScopeCommand, parseRunScopeOptions } from "./run-scope-command.mjs";
import { collectRunsQueueCommand, formatRunsQueueCommand } from "./run-queue.mjs";
import { PARENT_OPTIONS, QUEUE_OPTIONS, RUNS_ACTIONS, runsUsage, SELECTOR, validWaitSeconds, WHEN_IDLE_MAX_SECONDS } from "./runs-usage.mjs";
import { startWaitLines, watchStart } from "./start-wait.mjs";
import { formatGroupHelp } from "./command-help.mjs";
import { RUNS_COMMANDS } from "./runs-commands-help.mjs";

export const RUNS_HELP = formatGroupHelp(RUNS_COMMANDS);

export const RUNS_OPTIONS = Object.freeze({
  batch: { type: "string" }, reader: { type: "string" }, backend: { type: "string" }, cursor: { type: "string" }, space: { type: "string" }, account: { type: "string" },
  project: { type: "string", short: "p" }, path: { type: "string" }, cwd: { type: "string" },
  conversation: { type: "string" }, provider: { type: "string" }, name: { type: "string" }, worktree: { type: "string" },
  agent: { type: "string" }, "new-agent": { type: "boolean" }, "permission-override": { type: "string" },
  "idempotency-key": { type: "string" }, parent: { type: "string" }, "no-parent": { type: "boolean" },
  "run-parent": { type: "boolean" }, first: { type: "boolean" }, "move-plan": { type: "string" }, "confirm-restart": { type: "boolean" }, "when-idle": { type: "boolean" },
  "without-background-work": { type: "string" }, "stop-processes": { type: "string" },
  "expected-operation-id": { type: "string" }, "expected-revision": { type: "string" },
  "share-conversations": { type: "boolean" }, anyway: { type: "boolean" },
  redact: { type: "boolean" },
  timeout: { type: "string" }, json: { type: "boolean" },
});

export function parseRunsOptions(args) {
  const extracted = extractScopeArgs(args, RUNS_OPTIONS);
  if (extracted?.scopeArgs) return parseRunScopeOptions(extracted.scopeArgs);
  if (extracted?.stray) {
    throw Object.assign(
      new Error(runsUsage({ [extracted.stray]: true }, ["scope"], SWITCH_VALUES)),
      { code: "runs_request_invalid" },
    );
  }
  const { values, positionals } = parseArgs({ args, allowPositionals: true, strict: true, options: RUNS_OPTIONS });
  const unreadable = () => Object.assign(new Error(runsUsage(values, positionals, SWITCH_VALUES)), { code: "runs_request_invalid" });
  if (positionals[0] === "scope") throw unreadable();
  if (invalidReviewOptions(positionals[0], values) || values.anyway && (positionals[0] !== "switch-account" || values.conversation !== undefined)) throw unreadable();
  if (values.batch !== undefined) {
    if (positionals[0] !== "notify" || positionals.length !== 2) throw unreadable();
    values.batchMs = parseBatch(values.batch);
  }
  let stay;
  if (values["expected-operation-id"] !== undefined || values["expected-revision"] !== undefined) {
    const operationId = values["expected-operation-id"];
    const journalRevision = Number(values["expected-revision"]);
    if (positionals[0] !== "switch-account" || values.conversation !== undefined || values["confirm-restart"] ||
        !isDureDomainIdV1(operationId) || !Number.isSafeInteger(journalRevision) || journalRevision < 1) {
      throw unreadable();
    }
    stay = { operationId, journalRevision };
  }
  // Parent takes only its own options, and no other action takes them.
  if (positionals[0] === "parent"
    ? Object.keys(values).some((option) => !PARENT_OPTIONS.has(option))
    : values.parent !== undefined || values["no-parent"] !== undefined || values["run-parent"] !== undefined) {
    throw unreadable();
  }
  // Queue takes only its own options, and no other action takes --first.
  if (positionals[0] === "queue"
    ? Object.keys(values).some((option) => !QUEUE_OPTIONS.has(option))
    : values.first !== undefined) {
    throw unreadable();
  }
  // A conversation resume starts a new Agent, so the project selects where;
  // every other resume keeps its original workspace.
  if (positionals[0] !== "move" && values.conversation === undefined) assertNoConversationProjectOptions({ ...values,
    projectSpecified: Object.hasOwn(values, "project") && !(positionals[0] === "show" && values.redact),
    pathSpecified: Object.hasOwn(values, "path") });
  if (values.conversation === undefined && (values.agent !== undefined || values["new-agent"])) throw unreadable();
  return { ...values, stay, newAgent: values["new-agent"], movePlan: values["move-plan"], idempotencyKey: checkedIdempotencyKey(values["idempotency-key"]), rest: positionals,
    noParent: values["no-parent"], runParent: values["run-parent"], whenIdle: values["when-idle"], withoutWork: values["without-background-work"]?.split(","), stopProcesses: values["stop-processes"], shareConversations: values["share-conversations"],
    confirmRestart: values["confirm-restart"], permissionOverride: values["permission-override"], backendSpecified: values.backend !== undefined };
}

/** The actions that act on an Agent's runtime, each with its refusal of a
 * runtime it cannot act on, also when the backend records none. */
const NO_RUNTIME_CODES = Object.freeze({
  resume: "rehost_native_source_unavailable",
  "switch-account": "account_switch_source_unavailable",
});

// Actions whose optional third word sets a value.
const SWITCH_VALUES = Object.freeze({ notify: CHILD_RESULT_NOTIFY_MODES, recovery: RECOVERY_SWITCHES,
  "keep-awake": KEEP_AWAKE_SWITCHES, "follow-pr": ["on", "off"], "follow-checks": ["on", "off"], lifecycle: AGENT_LIFECYCLE_MODES });

/** Unwraps `backend_transport_remote_error` on a backend refusal so scripts
 * reading `.error.code` get the backend's typed refusal code (for example
 * `agent_runtime_source_busy`) rather than the generic transport wrapper, while
 * keeping `backend_transport_*` for genuine transport failures (#2662). */
function typedRunsError(error) {
  if (!error || error.code !== "backend_transport_remote_error" || typeof error.remoteCode !== "string") {
    return error;
  }
  return { ...error, code: error.remoteCode };
}

function withTypedRunsError(subreport) {
  if (!subreport || subreport.ok || !subreport.error) return subreport;
  return { ...subreport, error: typedRunsError(subreport.error) };
}

export async function collectRunsCommand({
  opts, resolveBackend, resolveAppBackend, resolveTarget, descriptor, command,
  requestBackend: requestOnce = performBackendProfileRequest, run, settle, present = presentAgentRunRuntime,
  presentRuntime = presentAgentRuntime, watch = watchStart, register, loadRegistry = () => ({ state: "absent", agents: [] }), callerBackend,
  currentDirectory = process.cwd, signal, environment = process.env, now, pause,
  errorOutput = (text) => process.stderr.write(`${text}\n`),
}) {
  const [action, selector] = opts.rest;
  const requestBackend = action === "switch-account" ? switchAdmissionRequest(requestOnce, { pause, signal, now }) : requestOnce;
  const base = { schemaVersion: 1, apiVersion: "dure.runs/v1", action };
  // What was asked, so text can repeat the request for the same Agent.
  const chosenBackend = opts.backendSpecified ? { backendProfileId: opts.backend } : {};
  const asked = { selector, ...chosenBackend };
  const failure = (error, details = {}) => ({ ...base, ok: false, ...details, error: typedRunsError(error) });
  // A resume that started its Agent also says what that start waits on.
  if (action === "review" || action === "answer") return collectReview({ opts, resolveBackend, requestBackend, loadRegistry, failure, base: { ...base, ...chosenBackend } });
  const withStartWait = async (report, { agentId, providerId }, backend) => {
    const startWait = report.ok ? await watch({ agentId, providerId, backend, requestBackend, hmuxCommand: command, now, pause }) : null;
    return startWait ? { ...report, startWait } : report;
  };
  if (opts.conversation !== undefined) {
    return collectConversationResume({ opts, base, withStartWait, chosenBackend, errorOutput, failure, resolveBackend, resolveAppBackend, descriptor,
      requestBackend, register, currentDirectory, loadRegistry, callerBackend, environment, native: { command, run, settle }, wait: { now, pause, signal } });
  }
  if (action === "scope") {
    return withTypedRunsError(await collectRunScopeCommand({
      opts, base, chosenBackend, failure, resolveBackend, requestBackend, loadRegistry, callerBackend, environment,
    }));
  }
  if (action === "queue") {
    return withTypedRunsError(await collectRunsQueueCommand({ opts, resolveBackend, requestBackend, usage: RUNS_HELP }));
  }
  if (action === "parent") {
    const selectors = opts.rest.slice(1);
    if (selectors.length === 0 || !selectors.every((value) => SELECTOR.test(value)) ||
        [opts.parent !== undefined, opts.noParent === true, opts.runParent === true].filter(Boolean).length !== 1 ||
        (opts.parent !== undefined && !SELECTOR.test(opts.parent))) {
      return failure({ code: "runs_request_invalid", message: runsUsage(opts, opts.rest, SWITCH_VALUES) });
    }
    let backend;
    try {
      backend = await resolveBackend();
      if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
      return { ...base, ...chosenBackend, ...withTypedRunsError(await collectAgentManagerChoice({ selectors, parent: opts.parent,
        runParent: opts.runParent === true, environment, registry: loadRegistry(), backend, resolveAppBackend, requestBackend })) };
    } catch (error) {
      return failure(backendRequestFailure(error, backend?.profile));
    }
  }
  if (opts.provider !== undefined || opts.name !== undefined || opts.idempotencyKey !== undefined || opts.worktree !== undefined ||
      !RUNS_ACTIONS.includes(action) ||
      (Object.hasOwn(SWITCH_VALUES, action) ? ![2, 3].includes(opts.rest.length) ||
        (opts.rest.length === 3 && !SWITCH_VALUES[action].includes(opts.rest[2]))
        : opts.rest.length !== ({ list: 1, rename: 3 }[action] ?? 2)) ||
      (action === "rename" && !opts.rest[2].trim()) ||
      (action !== "list" && !SELECTOR.test(selector)) ||
      (opts.cursor !== undefined && (action !== "list" || !isDureDomainIdV1(opts.cursor))) ||
      (opts.redact && (action !== "show" || opts.json || (opts.project !== undefined && !SELECTOR.test(opts.project)))) ||
      (action === "open" ? !opts.space : opts.space !== undefined) ||
      (opts.confirmRestart && !["resume", "switch-account", "move"].includes(action)) ||
      (opts.permissionOverride !== undefined && (action !== "resume" || !isPermissionOverride(opts.permissionOverride))) ||
      (opts.whenIdle && (action !== "switch-account" || !opts.confirmRestart)) ||
      (opts.shareConversations && (!["resume", "switch-account"].includes(action) || !opts.confirmRestart || !opts.account)) ||
      (opts.timeout !== undefined && (!opts.whenIdle || !validWaitSeconds(opts.timeout))) ||
      (opts.withoutWork && (!opts.whenIdle || !validWorkIds(opts.withoutWork))) ||
      (opts.stopProcesses !== undefined && (!opts.withoutWork || !parseStopProcesses(opts.stopProcesses))) ||
      (action === "move" ? (!SELECTOR.test(opts.project ?? "") || opts.path !== undefined || opts.cwd !== undefined || Boolean(opts.confirmRestart) !== Boolean(opts.movePlan)) : opts.movePlan !== undefined) ||
      (action === "switch-account" ? !SELECTOR.test(opts.account ?? "") : opts.account !== undefined)) {
    return failure({ code: "runs_request_invalid", message: runsUsage(opts, opts.rest, SWITCH_VALUES) });
  }
  const byAgent = opts.shareConversations ? await refuseSharingByAgent({ environment, loadRegistry }) : null;
  if (byAgent) return failure(byAgent);
  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
    const reduce = action === "handover" || action === "compact";
    const operation = "agent_runtime.reduce_context.v1";
    if (reduce && backend.profile.transport.kind !== "local") return failure({
      code: "agent_context_unsupported", message: "This command needs a running Claude agent on this computer.",
    });
    if (reduce) {
      const refused = backendCapabilityUnsupported(backend, operation, "reduce an agent's conversation");
      if (refused) return failure(refused);
    }
    // A project as people type it (project-selector.mjs); the move names its whole ID.
    const project = action === "move" ? await wholeProjectId(opts.project, { backend, requestBackend }) : {};
    if (project.error) return failure(project.error);
    if (action === "move" && opts.movePlan) {
      const projectMove = withTypedRunsError(withSelector(loadRegistry(), await collectAgentProjectMove({ agentId: selector,
        projectId: project.projectId, projectSelector: project.word, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart,
        backend, requestBackend })));
      return { ...base, ok: projectMove.ok, ...asked, projectMove, ...(!projectMove.ok ? { error: projectMove.error } : {}) };
    }
    const registry = loadRegistry();
    if (action === "list") {
      const { page, backend: listedBackend, error } = await listRunRecords({ backend, requestBackend, cursor: opts.cursor });
      return error ? failure(error) : { ...base, ok: true, backend: listedBackend, ...page,
        runs: (await observeRunStatuses(page.runs, { backend, requestBackend, registry }))
          .map((entry) => withSelector(registry, entry)) };
    }
    const found = await resolveRunAgent({ selector, registry, backend, requestBackend, strict: action === "switch-account",
      retry: (agentId) => exactRunRetry({ action, agentId, opts, backendId: backend.profile.id }) });
    // Switch and resume act on the Agent's runtime, read once more where it
    // showed none.
    const resolved = Object.hasOwn(NO_RUNTIME_CODES, action)
      ? await runtimeToActOn({ resolved: found, backend, requestBackend, registry }) : found;
    if (resolved.error) return failure(resolved.error);
    // App-launched, resumed and imported Agents have no spawn receipt; the
    // backend runtime projection still owns their account and recovery.
    const selected = resolved.run ?? resolved.agent;
    const owner = (agent = selected) => ({ ...asked, ...(resolved.run ? { run: agent } : { agent }) });
    const shutdownFor = (runtime) => shutdownRefusal(runtime?.result?.receipt?.providerId ?? selected.providerId);
    if (["resume", "switch-account"].includes(action)) {
      const ended = shutdownFor(resolved.runtime);
      if (ended) return failure(ended, owner());
    }
    // Only an Agent with a Run record gets here without a runtime.
    if (resolved.runtime?.result?.state === "unmanaged") {
      return failure({ code: NO_RUNTIME_CODES[action],
        message: noRuntimeReason({ run: resolved.run, backendId: backend.profile.id }) }, owner());
    }
    if (action === "notify") {
      if (opts.batchMs !== undefined || (opts.rest[2] === undefined && supportsBatch(backend))) {
        const { wakePolicy, error } = await requestWakePolicy({ backend, requestBackend, agentId: selected.agentId,
          batchMs: opts.batchMs, environment });
        if (error) return failure(error, owner());
        const report = { ...base, ok: true, ...owner(), wakePolicy };
        if (opts.batchMs !== undefined || !resolved.run || !(selected.parent || selected.parentAgent || selected.parentClient)) return report;
        const child = await requestChildResultPolicy({ backend, requestBackend, operationId: selected.operationId });
        return child.error ? failure(child.error, owner()) : { ...report, policy: child.policy };
      }
      // Only a Run started by another agent reports to anyone.
      if (!resolved.run) return failure({ code: "run_record_required", message: `${selector} has no Run record. ` +
        "Only a Run started with dure run reports to the agent that started it." }, owner());
      const { policy, error } = await requestChildResultPolicy({ backend, requestBackend,
        operationId: selected.operationId, notify: opts.rest[2] });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), policy };
    }
    if (action === "rename") {
      const called = runReference({ ...base, ...owner() }).name;
      const renamed = await requestAgentRename({ backend, requestBackend, agentId: selected.agentId,
        name: opts.rest[2], called, environment, loadRegistry, callerBackend });
      return renamed.error ? failure(renamed.error, owner()) : { ...base, ok: true,
        ...owner({ ...selected, givenName: renamed.name }), name: renamed.name, changed: renamed.changed, called };
    }
    if (reduce) {
      const { agentId } = selected;
      const { result } = await requestBackend(backend.profile, {
        requestId: randomUUID(), operation, requiredCapabilities: [operation],
        body: { schemaVersion: 1, agentId, action },
      }, backend.transportOptions);
      if (result?.schemaVersion !== 1 || result.agentId !== agentId || result.action !== action ||
          !(action === "handover" ? ["waiting", "writing", "starting", "uncertain"] : ["waiting", "compacting"]).includes(result.state)) {
        return failure({ code: "runs_response_invalid", message: "The backend did not confirm the request." }, owner());
      }
      return { ...base, ...owner(), ok: true, state: result.state };
    }
    if (action === "response") {
      const { answer, error } = await readFinalResponse({ backend, requestBackend, agentId: selected.agentId });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), answer };
    }
    if (action === "recovery") {
      const { pin, error } = await requestRecoveryPin({ backend, requestBackend, agentId: selected.agentId,
        pinned: opts.rest[2] === undefined ? undefined : opts.rest[2] === "off" });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), pin };
    }
    if (action === "follow-pr" || action === "follow-checks") {
      const { error, ...status } = await requestFollowChecks({ backend, requestBackend, agentId: selected.agentId,
        choice: opts.rest[2] });
      if (error) return failure(error, owner());
      return { ...base, ok: true, ...owner({ ...selected, followChecks: { ...selected.followChecks, enabled: status.followChecks } }), ...status };
    }
    if (action === "keep-awake") {
      const { keepAwake, error } = await requestKeepAwake({ backend, requestBackend, agentId: selected.agentId,
        keepAwake: opts.rest[2] === undefined ? undefined : opts.rest[2] === "on" });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), keepAwake };
    }
    if (action === "lifecycle") {
      const { lifecycle, error } = await requestAgentLifecycle({ backend, requestBackend, agentId: selected.agentId,
        mode: opts.rest[2] });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), lifecycle };
    }
    if (action === "move") {
      const projectMove = withTypedRunsError(await collectAgentProjectMove({ agentId: selected.agentId, projectId: project.projectId,
        projectSelector: project.word, backend, requestBackend }));
      return { ...base, ok: projectMove.ok, ...owner(), projectMove, ...(!projectMove.ok ? { error: projectMove.error } : {}) };
    }
    if (action === "resume") {
      const { permissionOverride } = opts;
      const problem = permissionRefusal(selected.providerId, permissionOverride, action) ??
        approvalRefusal(backend.profile, selected.providerId, permissionOverride);
      if (problem) return failure(problem, owner());
      const refused = await cloudResumeRefusal({ run: resolved.run, backend, requestBackend }, resolved.runtime?.result,
        { changesPermission: permissionOverride !== undefined });
      if (refused) return failure(refused, owner());
      const recover = opts.confirmRestart ? collectManagedRehostNamed : collectManagedRehostPreview;
      const recovery = withTypedRunsError(await recover({ opts: { rest: ["rehost", selector], confirmRestart: opts.confirmRestart },
        agentId: selected.agentId, runtime: resolved.runtime, resolveBackend: async () => backend, requestBackend,
        command, run, settle, permissionOverride }));
      const notice = permissionNotice(selected.providerId, permissionOverride);
      const report = {
        ...base, ok: recovery.ok, ...owner(), recovery,
        ...(notice && { permissionNotice: notice }),
        ...(recovery.supersededBy && { supersededBy: recovery.supersededBy }),
        ...(!recovery.ok && { error: recovery.error }),
      };
      return opts.confirmRestart && recovery.state !== "unchanged" ? withStartWait(report, selected, backend) : report;
    }
    const app = action === "open" ? (typeof descriptor === "function" ? descriptor() : descriptor) : undefined;
    if (action === "open" && !selected.operationId && !appPresentsAgentRuntime(app)) {
      // An app without the receipt-free contract can only place a Run by its
      // launch receipt; never fall back to launching a provider.
      return failure({ code: "run_record_required", message: `${selected.agentId} has no Run record, and the ` +
        "running Dure app cannot open an Agent without one. Update the app, or open the Agent from the app " +
        "that launched it; show, resume and switch-account work without one." }, owner());
    }
    const launch = action === "show" && resolved.run
      ? await collectRunLaunch({ run: resolved.run, backend, requestBackend }) : {};
    const runtime = resolved.runtime ?? await collectAgentRuntimeCommand({
      args: ["get", selected.agentId], resolveBackend: async () => backend, requestBackend, loadAgentList: () => registry });
    if (!runtime.ok) return failure(runtime.error, owner());
    if (action === "open" && !selected.operationId) {
      const presentation = await presentRuntime({ agent: selected, currentRuntime: runtime.result,
        target: await resolveTarget(opts.space), profile: backend.profile, descriptor: app });
      return { ...base, ok: true, ...owner(), presentation };
    }
    if (action === "switch-account") {
      const accountSwitch = withTypedRunsError(await collectRunAccountSwitch({ run: selected, observation: runtime.result, heldWake: runtime.heldWake,
        stay: opts.stay, anyway: opts.anyway, environment,
        account: opts.account, confirmRestart: opts.confirmRestart, shareConversations: opts.shareConversations,
        backend, requestBackend, native: { command, run, settle }, whenIdle: opts.whenIdle ? { withoutWork: opts.withoutWork,
          stopProcesses: opts.stopProcesses === undefined ? undefined : parseStopProcesses(opts.stopProcesses),
          timeoutMs: Number(opts.timeout ?? WHEN_IDLE_MAX_SECONDS) * 1000, signal, environment, now, pause,
          resolveBackend: () => resolveBackend({ takesChanges: true }), onWaiting: (event) => errorOutput(opts.json ? JSON.stringify(event)
            : formatAccountSwitchWaiting(event, runReference({ ...base, ...owner() }))),
        } : undefined }));
      return { ...base, ok: accountSwitch.ok, ...owner(), accountSwitch, ...(accountSwitch.supersededBy && { supersededBy: accountSwitch.supersededBy }), ...(!accountSwitch.ok ? { error: accountSwitch.error } : {}) };
    }
    if (action === "show") {
      const ended = shutdownFor(runtime);
      const refused = ended ?? runtime.heldWake ?? await cloudResumeRefusal({ run: resolved.run, backend, requestBackend }, runtime.result);
      const parent = resolved.run?.parentAgent && withSelector(registry, { agentId: resolved.run.parentAgent.agentId });
      const manager = await collectAgentManager({ agentId: selected.agentId, backend, resolveAppBackend, requestBackend,
        named: (entry) => withSelector(registry, entry) });
      const supersededBy = runtime.result.state === "stable" && namedAgent(runtime.result.supersededBy);
      const { continuedIn } = runtime;
      const [turnModel] = supersededBy || continuedIn ? [] : await readTurnModels(backend, [{ agentId: selected.agentId }], { requestBackend }) ?? [];
      const scopeSummary = await readRunScope({ backend, requestBackend, agentId: selected.agentId });
      return { ...base, ok: true, ...owner(), ...(parent?.selector ? { parentSelector: parent.selector } : {}),
        ...launch, ...manager, ...scopeSummary, ...(selected.followChecks && { reviewsSupported: supportsReviews(backend) }),
        ...await readWaitingMessages(backend, selected.agentId, { requestBackend }),
        ...(supersededBy && { supersededBy }), ...(continuedIn && { continuedIn }), ...(turnModel && { turnModel }), ...(refused && { resumeRefusal: refused }),
        ...(!ended && runtime.continuation && { continuation: runtime.continuation }), runtime: runtime.result };
    }
    const target = await resolveTarget(opts.space);
    const report = await readRunReceipt({ run: selected, backend, requestBackend });
    if (!report.receipt) return failure(report.error ?? { code: "run_receipt_unavailable" }, owner());
    const presentation = await present({ report, currentRuntime: runtime.result, target,
      profile: backend.profile, projectPath: runtime.result.projectionContext?.project?.rootPath,
      descriptor: app });
    return { ...base, ok: true, ...owner(), presentation };
  } catch (error) {
    if (opts.batchMs !== undefined) {
      const code = backendRefusalCode(error);
      if (code === "agent_runtime_wake_without_inbox") {
        return failure({ code, message: "--batch needs a durable inbox because Dure can only type into this terminal." });
      }
      if (code === "not_the_agent") {
        return failure({ code, message: "Only the recipient or the person can change its digest setting." });
      }
    }
    // The CLI's refusal from loadRegistry or resolveTarget ends the command.
    if (error instanceof CommandExit) throw error;
    return failure(isBackendRequestError(error) || !error?.code
      ? backendRequestFailure(error, backend?.profile)
      : { code: error.code, message: error.message });
  }
}

/** What the Apply of a preview that found no Agent carries as --agent. */
const NO_AGENT = "none";

async function collectConversationResume({ opts, base, withStartWait, chosenBackend, errorOutput, failure, resolveBackend, resolveAppBackend, descriptor,
  requestBackend, register, currentDirectory, loadRegistry, callerBackend, environment, native, wait }) {
  const ended = shutdownRefusal(opts.provider);
  if (ended) return failure(ended);
  if (opts.rest.length !== 1 || opts.rest[0] !== "resume" || !isDureDomainIdV1(opts.provider) ||
      (opts.project !== undefined && (opts.path !== undefined || !SELECTOR.test(opts.project))) ||
      (opts.path !== undefined && !opts.path) || (opts.account !== undefined && !isDureDomainIdV1(opts.account)) ||
      (opts.worktree !== undefined && (!opts.worktree || opts.path !== undefined)) ||
      opts.cwd !== undefined || opts.space !== undefined || opts.cursor !== undefined || opts.movePlan !== undefined ||
      opts.redact ||
      opts.whenIdle || opts.withoutWork || opts.stopProcesses !== undefined || opts.timeout !== undefined || opts.permissionOverride !== undefined ||
      // Only the Agent that has the conversation moves between accounts.
      (opts.shareConversations && (opts.newAgent || !opts.confirmRestart || opts.account === undefined)) ||
      (opts.agent !== undefined && (opts.newAgent || !isDureDomainIdV1(opts.agent) ||
        (opts.agent !== NO_AGENT && opts.idempotencyKey !== undefined)))) {
    return failure({ code: "runs_request_invalid", message: runsUsage(opts, opts.rest, SWITCH_VALUES) });
  }
  const byAgent = opts.shareConversations ? await refuseSharingByAgent({ environment, loadRegistry }) : null;
  if (byAgent) return failure(byAgent);
  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
    const remote = backend.profile.transport?.kind === "ssh";
    // A project as people type it (project-selector.mjs); both paths below name its whole ID.
    const previewWait = createPreviewWait({ json: opts.json, generatedKey: opts.idempotencyKey === undefined,
      warn: (text) => errorOutput(text.trimEnd()) });
    const project = await wholeProjectId(opts.project, { backend, requestBackend, previewWait });
    if (project.error) return failure(project.error);
    const asked = { conversationId: opts.conversation, providerId: opts.provider };
    const report = (raw) => {
      const conversationResume = withTypedRunsError(raw);
      const made = { ...base, ok: conversationResume.ok, conversationResume,
        ...(!conversationResume.ok ? { error: conversationResume.error } : {}) };
      return conversationResume.execution === "completed" ? withStartWait(made, conversationResume, backend) : made;
    };
    // Every refusal that names Agents prints the command that continues exactly
    // that one, and that leaves it alone if it still runs.
    const candidates = (agentIds) => agentIds.map((agentId) =>
      ({ agentId, retry: conversationAgentArgs({ ...asked, agentId, account: opts.account }) }));
    const refuse = (code, message, agentIds = []) => report({ ...asked, ...chosenBackend, ok: false, state: "refused",
      execution: "refused", candidates: candidates(agentIds), error: { code, message } });
    let holders;
    // An ID no backend would take is refused below, as for a new Agent.
    if (isDureProviderConversationRefV1(opts.conversation)) {
      try {
        // Someone who asks for another Agent only needs to know what runs.
        const scope = { ...asked, backend, requestBackend, native };
        holders = opts.newAgent ? await runningSessions(scope) : await conversationHolders(scope);
      } catch (error) {
        return failure(isBackendRequestError(error) ? backendRequestFailure(error, backend.profile)
          : { code: error.code, message: error.message });
      }
    }
    // The Apply of a preview that found none, and any request with a retry key,
    // is for one new Agent. It starts only while no other Agent has the
    // conversation, so a retry never continues or starts something else.
    const oneNewAgent = Boolean(opts.newAgent) ||
      Boolean(holders) && (opts.agent === NO_AGENT || opts.idempotencyKey !== undefined);
    // An older backend can't say who has it, but the app's Agent list may.
    const listed = holders !== null ? [] : loadRegistry().agents.filter((agent) =>
      agent.conversationId === opts.conversation && agent.provider === opts.provider).map((agent) => agent.id);
    let holder;
    let claimed = false;
    if (opts.agent !== undefined && !oneNewAgent) {
      if (!holders && !listed.includes(opts.agent)) return refuse("conversation_agent_changed", "This backend can't say " +
        "which Agent has this conversation. Nothing was started. Preview again.");
      // Naming an Agent chooses among several, and says whose conversation it
      // is when nothing else can.
      claimed = Boolean(holders) && !holders.agents.includes(opts.agent);
      if (claimed && (holders.agents.length > 0 || !await holders.mayBe(opts.agent))) {
        return refuse("conversation_agent_changed", `${opts.agent} doesn't have this conversation any more. Nothing was ` +
          "started. Preview again.", holders.agents);
      }
      holder = opts.agent;
    } else if (holders && !oneNewAgent) {
      if (holders.agents.length > 1 || !holders.complete) {
        return refuse("conversation_agents_ambiguous", "Several Agents have this conversation, so none was chosen and " +
          "nothing was started. Continue one of them, or add --new-agent.", holders.agents);
      }
      [holder] = holders.agents;
    }
    // Local paths resolve from here; an SSH backend resolves its own absolute paths.
    const folder = (path) => path === undefined || remote ? path : resolvePath(currentDirectory(), path);
    if (holder) {
      return report(await collectConversationAgentResume({ ...asked, ...chosenBackend, retry: opts.agent !== undefined, claimed,
        agent: withSelector(loadRegistry(), { agentId: holder }),
        recorded: !holders || holders.recorded.includes(holder),
        runningElsewhere: (holders?.running ?? []).filter(({ agentIds }) => !agentIds.includes(holder)),
        asked: { name: opts.name, projectId: project.projectId, projectPath: folder(opts.path), worktreePath: folder(opts.worktree), remote },
        account: opts.account, confirmRestart: opts.confirmRestart, shareConversations: opts.shareConversations,
        backend, requestBackend, native, wait }));
    }
    if (opts.project === undefined && opts.path === undefined && opts.worktree === undefined && remote) {
      return failure({ code: "runs_request_invalid",
        message: "Select the project on this SSH backend with --project and its name or ID, an absolute --path or an absolute --worktree." });
    }
    const worktreePath = folder(opts.worktree);
    const projectPath = opts.project !== undefined ? undefined : worktreePath ?? folder(opts.path ?? ".");
    const agentLookup = opts.newAgent ? "not_asked" : holders === null ? "unsupported" : "none";
    // Said on stderr too, as a script reads no preview.
    const notice = newAgentNotice({ agentLookup, hmuxAnswered: holders?.hmuxAnswered ?? true });
    if (notice) errorOutput(notice);
    return report(await collectRunConversationResume({
      ...asked, ...chosenBackend, previewWait, agentLookup, notice, running: holders?.running ?? [],
      heldBy: opts.newAgent ? [] : candidates(holders?.agents ?? listed),
      mayHaveIt: !opts.newAgent && holders ? async (place) => {
        const { here, others } = await holders.mayHaveIt(place);
        return { here: candidates(here), others };
      } : undefined,
      // A writer that appears after the lookup above refuses the start late.
      // Asked once more, the one Agent bound to the only session here that runs
      // the conversation now is named (#2883).
      runsItNow: !opts.newAgent && holders ? (except) =>
        agentRunningConversation({ ...asked, backend, requestBackend, native, except }) : undefined,
      earlierAgents: opts.newAgent ? (except) => earlierHolders({ ...asked, backend, requestBackend, native, except }) : undefined,
      projectId: project.projectId, projectPath, worktreePath,
      agentName: opts.name, environment, loadRegistry, callerBackend, account: opts.account, idempotencyKey: opts.idempotencyKey,
      confirmRestart: opts.confirmRestart, backend, resolveAppBackend, requestBackend, register,
      descriptor: typeof descriptor === "function" ? descriptor() : descriptor,
    }));
  } catch (error) {
    return failure(isBackendRequestError(error) || !error?.code
      ? backendRequestFailure(error, backend?.profile)
      : { code: error.code, message: error.message });
  }
}

/** A --when-idle wait that ended before the backend answered exits as dure wait does. */
const WAIT_EXIT_CODES = Object.freeze({ timed_out: 124, interrupted: 130 });

/** Resume, and an account switch that restarts its exited target, is
 * finished only after native execution and binding publication. */
export function runsCommandExitCode(report) {
  const { accountSwitch, recovery, projectMove } = report.conversationResume ?? report;
  return (!report.ok && WAIT_EXIT_CODES[accountSwitch?.waited?.outcome]) ||
    managedRecoveryExitCode({ ok: report.ok, state: (accountSwitch ?? recovery ?? projectMove)?.state }, 2);
}

/** A listed Run's name, with the handle that selects it beside a given name.
 * The app's own list shows the same given name, which is no handle. */
const listedName = ({ givenName, selector, name }) => givenName === undefined ? selector ?? name
  : `${givenName} (${selector && selector !== givenName ? selector : name})`;

export function formatRunsCommand(report, nowMs = Date.now()) {
  if (report.error?.code === "provider_service_ended") return report.error.message;
  const { backendProfileId } = report.conversationResume ?? report;
  return [runsReportText(report, nowMs), ...startWaitLines(report.startWait, backendProfileId)].join("\n");
}

function runsReportText(report, nowMs) {
  if (report.action === "review" || report.action === "answer") return formatReview(report);
  const timeout = previewTimeoutText(report.error);
  if (timeout) return timeout;
  if (report.conversationResume) return report.conversationResume.keepsAgent
    ? formatConversationAgentResume(report.conversationResume) : formatRunConversationResume(report.conversationResume);
  const reference = runReference(report);
  if (report.supersededBy && !report.ok) return formatSupersededRefusal(report, reference);
  if (report.projectMove) return formatAgentProjectMove(report.projectMove, reference);
  if (report.accountSwitch) return formatRunAccountSwitch(report.accountSwitch, reference);
  if (report.action === "scope") return formatRunScopeCommand(report);
  if (report.action === "queue") return formatRunsQueueCommand(report);
  if (!report.ok) return withAgentId([
    `${report.error.remoteCode ?? report.error.code}: ${namedMessage(report.error, reference, "Run request failed")}`,
    ...formatRunCandidates(report.error.candidates, { short: true }),
    ...(report.recovery?.continuation ? formatRunRecovery(report.recovery, reference) : []),
  ], reference).join("\n");
  if (report.action === "list") return [
    "NAME\tPROVIDER\tRECOVERY\tLIVE\tLAUNCH STATE (not liveness)\tPULL REQUEST",
    ...report.runs.map((entry) =>
      `${listedName(entry)}\t${entry.providerId}\t${entry.recovery ?? "unknown"}\t${livenessCell(entry, nowMs)}\t${entry.launchState}\t${pullRequestCell(entry)}`),
    ...report.runs.flatMap((entry) => (!entry.settlement || ["launch_failed", "unobservable"].includes(entry.settlement.state)) && ["let_go", "unknown"].includes(entry.firstPrompt?.state)
      ? firstPromptLines(entry.firstPrompt, { name: listedName(entry), selector: entry.agentId, backendId: report.backendProfileId }) : []),
    ...pullRequestObservationLines(report.pullRequestObservation, nowMs),
    ...(report.nextCursor ? [`Next cursor: ${report.nextCursor}`] : []),
  ].join("\n");
  if (report.action === "resume") {
    const lines = formatRunRecovery(report.recovery, reference);
    if (report.permissionNotice) lines.push(report.permissionNotice);
    return lines.join("\n");
  }
  if (report.action === "notify") {
    const mode = report.policy ? formatChildResultPolicy(report.policy, reference.name) : "";
    return report.wakePolicy ? `${mode ? mode + ", " : reference.name + ": "}batch ${batchDuration(report.wakePolicy.batchMs)}` : mode;
  }
  if (report.action === "recovery") return formatRecoveryPin(report.pin, reference.name);
  if (report.action === "follow-pr" || report.action === "follow-checks") return formatFollowChecks(report, reference.name);
  if (report.action === "handover" && report.state === "uncertain")
    return "The new conversation started, but its handover may not have arrived. Open the agent in Dure to send it again or to dismiss it.";
  if (report.action === "handover" && report.state === "starting")
    return "The new conversation is starting. If it asks a question in its terminal, answer it there.";
  if (report.action === "handover" || report.action === "compact") return report.state === "waiting"
    ? "Starts when the agent finishes its current work."
    : report.action === "handover" ? "Writing a handover…" : "Compacting";
  if (report.action === "keep-awake") return formatKeepAwake(report.keepAwake, reference.name);
  if (report.action === "lifecycle") return formatAgentLifecycle(report.lifecycle, reference.name);
  if (report.action === "parent") return formatAgentManagerChoice(report);
  if (report.action === "response") return formatFinalResponse(report.answer, reference);
  if (report.action === "rename") return withAgentId([formatAgentRename(report)], reference).join("\n");
  if (report.action === "open") {
    return `${reference.name}: ${report.presentation.state} ${report.presentation.pane?.spaceId}/${report.presentation.pane?.panelId}`;
  }
  return formatRun(report, reference, nowMs).join("\n");
}

/** The LIVE column: a Run that rests says for how long. */
const livenessCell = ({ liveness, restingSinceMs }, nowMs) =>
  liveness === "resting" ? restingFor(restingSinceMs, nowMs) : liveness ?? "unknown";

function formatRun(report, reference, nowMs) {
  const { run, runtime, parentSelector, manager, supersededBy, continuedIn } = report;
  const source = runtime.receipt?.authority?.authority;
  // Sessions and workspaces are taken by their short IDs (short-id.mjs); the
  // Agent's ID is shown as its reference says, and the operation whole, as
  // --operation-id takes it.
  const show = shortIds([reference.agentId, source?.binding.sessionId, source?.runtimeWorkspaceId,
    run?.parent?.sessionId, run?.parent?.workspaceId, manager?.sessionId, manager?.workspaceId]
    .filter((id) => id !== undefined));
  // Open, switch-account and resume act on the recorded runtime and are refused
  // without one. Its provider may still run, when only recording it failed.
  const hasRuntime = runtime.state !== "unmanaged";
  const applying = runtime.pendingNativeRehost?.state === "applying";
  return withAgentId([
    ...(supersededBy || continuedIn ? [`${reference.name}: ${supersededBy ? supersededMessage(supersededBy) : continuedMessage(continuedIn)}`] : hasRuntime ? [
      `${reference.name}: ${applying ? "applying" : runtimeStateLabel(runtime)} runtime selection`,
      "Selection is durable metadata, not current process liveness.",
    ] : [`${reference.name}: no runtime recorded on its backend, which open, switch-account and resume need`]),
    ...formatRunLaunch(report, reference),
    ...formatRunScopeSummary(report.scope, reference),
    ...formatLastStart(runtime, nowMs), ...formatWaitingMessages(report.waitingMessages),
    ...formatTurnModel(report.turnModel, nowMs),
    ...(source ? [`Session: ${show(source.binding.sessionId)}`, `Workspace: ${show(source.runtimeWorkspaceId)}`] : []),
    ...(run ? [
      `Operation: ${run.operationId}`,
      ...formatRunLifecycleLine(run),
      ...pullRequestLines(run, nowMs),
      ...followChecksLine(run, report.reviewsSupported),
      ...(run.parentAgent ? [`Parent agent: ${parentSelector ?? "not in the app's Agent list"}`] : []),
      ...(run.parent ? [`Parent session: ${show(run.parent.sessionId)} --workspace ${show(run.parent.workspaceId)}`] : []),
      ...(run.sendDelivery ? [`Send delivery: ${run.sendDelivery} (dure send uses only its durable inbox)`] : []),
    ] : ["No Run record: launched, resumed or imported by the app."]),
    ...formatAgentManager(report, show),
    ...(supersededBy || continuedIn ? [openHolder(supersededBy ?? continuedIn, reference)] : hasRuntime ? [
      `Open: ${runCommandLine(reference, "open")} --space <space-id>`,
      ...(report.resumeRefusal?.code === "provider_service_ended" ? [] : nativeRehostLines(runtime.pendingNativeRehost, report.continuation)),
      ...(report.resumeRefusal ? [report.resumeRefusal.message] : [
        `Switch account: ${runCommandLine(reference, "switch-account")} --account <account>`,
        ...(applying ? [] : [`Recover: ${runCommandLine(reference, "resume")}`]),
      ]),
    ] : []),
  ], reference);
}
