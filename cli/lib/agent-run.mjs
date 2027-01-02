import { WAKE_POLICY } from "./inbox-wake-policy.mjs";
import { terminalApprovalLines } from "./permission-override.mjs";
import { createHash } from "node:crypto";
import { isAbsolute, relative, sep } from "node:path";
import { AppControlClientError, isAppConnectionError, requestAppControl } from "./app-control-client.mjs";
import {
  agentSpawnErrorReport,
  agentSpawnQueryExitCode,
  collectAgentSpawnQuery,
} from "./agent-spawn-query.mjs";
import { createPreviewWait } from "./agent-spawn-preview.mjs";
import { AGENT_SPAWN_UNATTENDED_CAPABILITY } from "./agent-start-query.mjs";
import { TERMINAL_ONLY_REFUSALS } from "./refusal-records.mjs";
import { claimPlannedName } from "./agent-name.mjs";
import { formatRunReceipt } from "./spawn-receipt-text.mjs";
import { wholeProjectId } from "./project-selector.mjs";
import { resolveAppSelectedAccount, selectedAccountNotOnBackend } from "./app-selected-account.mjs";
import { backendCapabilityUnsupported, backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { readRegisteredAccountProfiles, registeredAccountUnavailableMessage, selectRegisteredAccount } from "./registered-account-profiles.mjs";
import { onThisComputer } from "./recovery-accounts.mjs";
import { accountRefusal, MULTIPLE_ACCOUNTS_UNSUPPORTED } from "./spawn-credential-refusal.mjs";
import { recoveryPinUnsupported, requestRecoveryPin } from "./recovery-pin.mjs";
import { agentLifecycleUnsupported, requestAgentLifecycle } from "./agent-lifecycle.mjs";
import { childResultPolicyUnsupported, requestChildResultPolicy } from "./run-child-results.mjs";
import { withLaunchNamesakes } from "./run-namesakes.mjs";
import { launchNamesakeLine } from "./live-agent-names.mjs";
import { hostName, readHostWarnings } from "./run-host-check.mjs";
import { sendDeliveryUnsupported } from "./send-delivery.mjs";
import { appAdoptsBackgroundRuns, formatRunPresentation, runReceiptGuidance } from "./run-presentation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { startWaits } from "./run-startup-gate.mjs";
import { shortId } from "./short-id.mjs";
import { nobodyAtTerminal } from "./contracts/caller-agent-environment.mjs";
import { validSpawnParentClient } from "./contracts/spawn-parent.mjs";
import { enableMessagesCommand, introduceCaller, messagesFromBackend, recordRunParent } from "./client-introduction.mjs";
import { limitResetTime } from "./usage-pace.mjs";

export function defaultAgentRunName(providerId, idempotencyKey) {
  const suffix = createHash("sha256")
    .update(idempotencyKey)
    .digest("hex")
    .slice(0, 12);
  const provider = providerId
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .slice(0, 48)
    .replace(/-+$/g, "");
  return `${provider}-${suffix}`;
}

// New delegates naming to the backend. Legacy spawn keeps its old rule.
export function runDestination(opts, { providerId, legacySpawn, idempotencyKey, placeChoice }) {
  const explicit = typeof opts.worktree === "string" ? opts.worktree : undefined;
  const suppliedName = opts.name || explicit;
  const agentName = suppliedName || (legacySpawn ? defaultAgentRunName(providerId, idempotencyKey) : undefined);
  const legacyWorktree = legacySpawn && (opts.agent || opts.prompt) && opts.worktree !== false;
  const worktreeName = explicit || (legacyWorktree ? agentName : undefined);
  // With no worktree, New reuses the plan on retry or creates a worktree in Git.
  const letBackendChoose = placeChoice?.destination.kind === "here" && opts.worktree === undefined;
  const worktree = opts.cloud ? { kind: "cloud", ...(opts.environmentId === undefined ? {} : { environmentId: opts.environmentId }) }
    : worktreeName ? {
      kind: "dedicated",
      ...(opts.baseCommit !== undefined ? { base_commit_sha: opts.baseCommit } : {}),
      branch: opts.branch ?? `agent/${worktreeName}`,
    } : letBackendChoose ? undefined : { kind: "project_root" };
  return { suppliedName, agentName, worktree };
}

// Neither pre-launch question can start a Run. Even when the window took
// the question, a timeout leaves the CLI free to consult the backend.
function launchQueryUnavailable(error) {
  return isAppConnectionError(error) || launchQueryTimedOut(error);
}

function launchQueryTimedOut(error) {
  return error instanceof AppControlClientError && error.code === "frontend_timeout";
}

/**
 * Resolve a new Run's interface through the app's existing preference authority.
 * An undefined result leaves no pin, so the backend starts the provider's
 * structured runtime when it has one and plans a terminal session otherwise.
 * An app that cannot be reached shows no pane, so its Run starts as a
 * background one does.
 */
export async function resolveAgentRunInteractionPreference(
  { descriptor, presenting, profile },
  requestClient = requestAppControl,
) {
  if (!descriptor) return undefined;
  // Without a pane a Run starts in a terminal, as it did while the app's
  // background lifecycle adopted only terminal Runs; it adopts chat Runs too.
  const background = () => appAdoptsBackgroundRuns(descriptor, profile) ? "native_cli" : undefined;
  if (!presenting) return background();
  if (
    !Array.isArray(descriptor.capabilities) ||
    !descriptor.capabilities.includes("agent.launch_preference_v1")
  ) {
    return "native_cli";
  }
  let preference;
  try {
    preference = await requestClient({ descriptor, path: "/agent/launch-preference" });
  } catch (error) {
    if (launchQueryUnavailable(error)) return background();
    throw error;
  }
  if (
    preference?.ok !== true ||
    preference.schemaVersion !== 1 ||
    !["native_cli", null].includes(preference.interactionPreference)
  ) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure client returned an invalid Agent pane preference.",
    );
  }
  return preference.interactionPreference ?? undefined;
}

/**
 * Resolve a new Run's interface. An explicit runtime wins wherever the command
 * runs: terminal pins a terminal session and chat requires the provider's chat
 * runtime. Without one, the app's preference applies, and a Terminal default
 * may start in chat when the execution host has no terminal integration, unless
 * the presenting app is too old to show a chat Run.
 */
export async function resolveAgentRunInterface(
  { runtime, descriptor, presenting, profile },
  requestClient = requestAppControl,
) {
  if (runtime === "terminal") return { runtime, interactionPreference: "native_cli", chatFallback: false };
  if (runtime === "chat") return { runtime, interactionPreference: undefined, chatFallback: false };
  const interactionPreference = await resolveAgentRunInteractionPreference(
    { descriptor, presenting, profile },
    requestClient,
  );
  return {
    runtime: undefined,
    interactionPreference,
    chatFallback: interactionPreference === "native_cli" &&
      (!presenting || descriptor?.capabilities?.includes("agent.launch_preference_v1") === true),
  };
}

/** What `dure run` says when a Terminal default started in chat instead. */
export function interactionFallbackNotice(fallback, providerId) {
  const missing = fallback.reasonCode === "provider_executable_unavailable"
    ? `${providerId} CLI for a terminal session`
    : `Dure-managed terminal integration for ${providerId}`;
  return `The execution host has no ${missing}, so this Run uses its chat runtime instead. ` +
    "Pass --runtime terminal to require a terminal session.\n";
}

/** The check a refused terminal plan failed, when chat may not need it. */
function terminalOnlyRefusal(report) {
  return report.kind === "dure.agent_spawn.error" &&
    report.error?.remoteCode === "agent_spawn_provider_preflight_failed" &&
    TERMINAL_ONLY_REFUSALS.has(report.error.reasonCode)
    ? report.error.reasonCode
    : null;
}

function plannedInteractionProfile(receipt) {
  const plan = receipt?.plan;
  if (plan?.launch?.interactionProfile !== undefined) return plan.launch.interactionProfile;
  // Backends before canonical launch plans only planned terminal sessions.
  return plan?.sessionId !== undefined ? "native_cli" : null;
}

/**
 * Resolve a non-secret, generation-pinned credential before Run preview. The
 * app decides while it answers. An explicit account it does not list, or asks
 * about while it cannot be reached, resolves through the backend registry. An
 * omitted account is the app's selection: an unreachable app's is the one it
 * last published to its own backend (`resolveAppBackend`), and the Run stops
 * when that is unknown instead of silently changing its account.
 */
export async function resolveAgentRunAccount({ descriptor, providerId, backendProfileId, account, backend,
  platform = process.platform, resolveAppBackend, requestBackend = performBackendProfileRequest, requestClient = requestAppControl }) {
  if (providerId === "auto") {
    if (account !== undefined) throw new AppControlClientError("agent_spawn_request_invalid",
      "Choose a service to use a specific account.");
    return undefined;
  }
  const appSelects = descriptor?.capabilities?.includes("agent.launch_account_v1") === true;
  if (account === "default" || (account === undefined && !appSelects)) return { kind: "provider_default" };
  if (account !== undefined && platform === "win32" && !PROVIDERS[providerId]?.accountsOnWindows &&
    backend?.profile && onThisComputer(backend.profile)) {
    throw new AppControlClientError(MULTIPLE_ACCOUNTS_UNSUPPORTED, accountRefusal(MULTIPLE_ACCOUNTS_UNSUPPORTED).message);
  }
  let appError = new AppControlClientError("client_account_unavailable",
    "Selecting an account requires a connected app with agent.launch_account_v1 support.");
  if (appSelects) {
    try {
      return await resolveAppRunAccount({ descriptor, providerId, backendProfileId, account, requestClient });
    } catch (error) {
      // An app that answers decides, except that the backend may have an
      // explicit account the app does not list.
      const unlisted = account !== undefined && error?.code === "agent_launch_account_unavailable";
      if (!unlisted && !launchQueryUnavailable(error)) {
        throw selectedAccountNotOnBackend(error, { providerId, backendId: backendProfileId }) ?? error;
      }
      appError = error;
    }
  }
  try {
    if (!backend?.profile) throw (!appSelects && backend?.error) || appError;
    if (account !== undefined) {
      return await resolveRegisteredRunAccount({ providerId, account, backend, requestBackend, appError });
    }
    const selected = await resolveAppSelectedAccount({ providerId, appChannel: descriptor.channel, backend,
      resolveAppBackend, requestBackend });
    if (!selected) throw appError;
    return selected;
  } catch (error) {
    if (!launchQueryTimedOut(appError)) throw error;
    const reason = error === appError
      ? "The backend could not confirm the Run account. Nothing was started."
      : error.message;
    throw new AppControlClientError(error.code, `The Dure app did not answer in time. ${reason}`, { cause: error });
  }
}

/** runs switch-account launches any account registered on the backend, so a
 * Run accepts the same IDs even when the app lists the account under another
 * or cannot be reached. */
async function resolveRegisteredRunAccount({ providerId, account, backend, requestBackend, appError }) {
  let profiles;
  try {
    profiles = await readRegisteredAccountProfiles({ providerId, backend, requestBackend });
  } catch {
    throw appError;
  }
  if (!profiles) throw new AppControlClientError("agent_launch_account_profiles_invalid",
    "The backend returned invalid credential profile handles.");
  const profile = selectRegisteredAccount(profiles, account);
  if (profile) {
    return { kind: "credential_reference", reference_id: profile.referenceId,
      credential_generation: profile.credentialGeneration };
  }
  // The app may list an account the backend does not, so its outage stays the cause.
  if (launchQueryUnavailable(appError)) throw appError;
  throw new AppControlClientError("agent_launch_account_unavailable", registeredAccountUnavailableMessage({
    providerId, account, profiles, backendId: backend.profile.id }));
}

async function resolveAppRunAccount({ descriptor, providerId, backendProfileId, account, requestClient }) {
  const response = await requestClient({ descriptor, path: "/agent/launch-account",
    body: { providerId, backendProfileId, ...(account === undefined ? {} : { account }) } });
  const profile = response?.executionProfile;
  if (response?.ok !== true || response.schemaVersion !== 1 || !profile ||
      (profile.kind !== "provider_default" && (profile.kind !== "credential_reference" ||
        !isDureDomainIdV1(profile.reference_id) || !isDureDomainIdV1(profile.credential_generation))) ||
      (account !== undefined && profile.reference_id !== account)) {
    throw new AppControlClientError("client_account_response_invalid", "The app did not confirm the requested Run account.");
  }
  return profile;
}

// A provider pin alone keeps every allowed login in that service available.
// Only an explicit account resolves an execution profile before selection.
export async function resolveRunSelection(level, options) {
  if (!level) return { executionProfile: await resolveAgentRunAccount(options) };
  if (options.account === undefined) return { workLevel: level };
  const executionProfile = await resolveAgentRunAccount({ ...options, providerId: level.providerId });
  return { workLevel: { ...level, executionProfile } };
}

function providerLine({ providerId, executionProfile, model, effort }, notice, target) {
  const account = notice.accountName || executionProfile.reference_id || "default account";
  const window = notice.window === "weekly" ? " this week" : notice.window === "5h" ? " in this 5-hour window" : "";
  const why = notice.reason === "room" && Number.isInteger(notice.leftPercent)
    ? `${notice.leftPercent}% left${window} at the last check`
    : notice.reason === "only_login" ? "only available account"
      : notice.reason === "planned" ? "same choice as the original plan" : "selected automatically";
  const skipped = notice.leftOut?.length
    ? " Used the latest recorded usage for confirmed logins and skipped unconfirmed ones." : "";
  if (notice.workLevel) {
    const { kind } = notice.workLevel;
    const name = kind[0].toUpperCase() + kind.slice(1);
    return `${name} work uses ${providerId} (${account}) on ${target}, ${model} at ${effort} effort, ${why}.${skipped}`;
  }
  return `Auto chose ${providerId} (${account}) on ${target}, ${why}.${skipped}`;
}

function launchAccountWarning({ receipt, accountNotice }, selectedProfile, fixed, shared) {
  const cause = selectedProfile.reference_id ?? "Default account";
  const { executionProfile, worktree } = receipt.plan.request;
  const chosen = executionProfile.reference_id ?? "the default account";
  const { reason, alternative, limit } = accountNotice;
  if (reason === "planned") {
    return { code: "account_already_planned", cause, message: `Using ${chosen} for this Run, as when it was first sent.` };
  }
  if (reason === "first") {
    const left = `${accountNotice.leftPercent}% left`;
    const why = accountNotice.resetsAtMs === undefined ? left : `${left}, its week ends ${limitResetTime(accountNotice.resetsAtMs)}`;
    return { code: "account_used_first", cause, message: `Using ${chosen} for this Run: ${why}.` };
  }
  const window = limit.window === "5h" ? "5-hour" : limit.window;
  const scope = limit.scope ? ` for ${limit.scope}` : "";
  const reset = limitResetTime(limit.resetsAtMs);
  const reasonKept = worktree?.kind === "cloud" && worktree.environmentId
    ? ", because this cloud environment belongs to it"
    : fixed ? ", as you chose it" : "";
  const move = shared ? `Using ${chosen}, the lead’s account, because no other eligible account was known to have room.`
    : `Using ${chosen} for this Run.`;
  const action = executionProfile.reference_id !== selectedProfile.reference_id ? move
    : `Keeping ${chosen}${reasonKept}. ` +
      (alternative ? `Account ${alternative} has room. Use --account ${alternative}.` : "This Run may stop at its first answer.");
  return { code: "account_at_limit", cause, message: `${selectedProfile.reference_id ?? "The default account"} is at its ${window} limit${scope} until ${reset}. ${action}` };
}

export async function collectAgentRun(options = {}) {
  const refused = options.placeChoice?.refusal;
  const result = refused
    ? { report: agentSpawnErrorReport("preview", refused.code, Date.now(), 0, refused), presentationProject: null }
    : await runWhereChosen(options);
  const error = result.report.error;
  if (error?.remoteCode === "cloud_task_private") {
    const { CLOUDS } = await import("./run-place.mjs");
    const { privateFinding } = await import("./contracts/start-place.mjs");
    const cloud = CLOUDS[options.providerId] ?? "the cloud";
    const lines = (error.findings ?? []).map(privateFinding).join(", ");
    const why = lines ? ` ${lines}.` : "";
    const asked = !options.placeChoice ? "--cloud" : options.placeChoice.context.onlyIfChosen ? "" : "--cloud-if-possible";
    error.message = "This task wasn't sent to " + cloud + "." + why +
      ` Change the text and run the command again, or ${asked ? `use --here instead of ${asked}` : "add --here"} to run it on this computer.` +
      (options.generatedKey ? "" : " Use a new --idempotency-key when you change the text.") +
      " Only a person can send it as it is, in Dure.";
  }
  return result;
}

async function runWhereChosen(options) {
  const start = (chosen) => withLaunchNamesakes(chosen, startAgentRun);
  if (options.placeChoice?.destination.kind !== "cloud") {
    const result = await start(options);
    if (result.report.receipt?.recovery?.error_code === "cloud_start_refused") {
      await (await import("./run-cloud-refused.mjs")).adviseCloudStart(options, result.report);
    }
    return result;
  }
  return (await import("./run-cloud-refused.mjs")).startWhereTaken(options, start);
}

async function startAgentRun({
  newAgent = false,
  unattended: nobodyThere = nobodyAtTerminal(),
  issue,
  registry,
  appSelected = false,
  explicitAccount = false,
  implicitProject = false,
  projectId,
  projectPath,
  providerId, workLevel,
  agentName,
  agentNameSupplied,
  prompt,
  idempotencyKey,
  generatedKey = false,
  worktree = newAgent ? undefined : { kind: "project_root" },
  permissionOverride,
  handOff,
  model,
  effort,
  executionProfile,
  setupCommand,
  includePresentationProject,
  backend,
  deadlineMs,
  requestBackend,
  interactionPreference,
  runtime,
  chatFallback = false,
  parent,
  parentSource,
  startedByAgent,
  sendDelivery,
  notify,
  notifyBatchMs,
  noRecovery = false,
  placeChoice,
  ephemeral = false,
  verbose = false,
  json = false,
  introduce = introduceCaller,
  recordRun = recordRunParent,
  messagesFrom = messagesFromBackend,
  warn = (text) => process.stderr.write(text),
} = {}) {
  const startedAt = Date.now();
  const failed = (action, code, details = {}) => {
    const observedAtMs = Date.now();
    return agentSpawnErrorReport(action, code, observedAtMs, Math.max(0, observedAtMs - startedAt), {
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      ...(backend?.profile ? { profileId: backend.profile.id } : {}),
      ...details,
    });
  };
  // What the planned Run records before its child can act: which outcomes
  // reach its parent, and whether recovery may move it to another account.
  const recordBeforeStart = [
    notify !== undefined && {
      what: "notify policy",
      unsupported: childResultPolicyUnsupported,
      record: (receipt) => requestChildResultPolicy({ backend, requestBackend: requestBackend ?? performBackendProfileRequest,
        operationId: receipt.operationId, notify }),
    },
    noRecovery && {
      what: "recovery pin",
      unsupported: recoveryPinUnsupported,
      record: (receipt) => requestRecoveryPin({ backend, requestBackend: requestBackend ?? performBackendProfileRequest,
        agentId: receipt.plan.agentId, pinned: true }),
    },
    ephemeral && {
      what: "agent lifecycle",
      unsupported: agentLifecycleUnsupported,
      record: (receipt) => requestAgentLifecycle({ backend, requestBackend: requestBackend ?? performBackendProfileRequest,
        agentId: receipt.plan.agentId, mode: "ephemeral" }),
    },
  ].filter(Boolean);
  // A fact the backend can't record is refused before anything is planned,
  // and so is an inbox the provider has none of.
  const automatic = providerId === "auto";
  if (automatic && (!newAgent || executionProfile || worktree?.kind === "cloud")) {
    return { report: failed("preview", "agent_spawn_request_invalid", {
      disposition: "terminal", message: "Use --provider auto on a new local or remote Run without --account.",
    }), presentationProject: null };
  }
  const refused = (notifyBatchMs === undefined ? null : backendCapabilityUnsupported(backend, WAKE_POLICY, "hold messages for a digest")) ??
    (automatic ? null : await sendDeliveryUnsupported({ providerId, sendDelivery, notifyBatchMs, backend, deadlineMs })) ??
    recordBeforeStart.map((fact) => fact.unsupported(backend)).find(Boolean);
  if (refused) {
    const { code, ...details } = refused;
    return { report: failed("preview", code, { disposition: "terminal", ...details }), presentationProject: null };
  }
  // Resolve the typed project once for all previews, including a chat fallback.
  const previewWait = createPreviewWait({ deadlineMs, generatedKey, json, warn });
  const project = await wholeProjectId(projectId, { backend, requestBackend, previewWait });
  if (project.error) {
    const { code, ...details } = project.error;
    if (code === "backend_projects_request_invalid") details.disposition = "terminal";
    return { report: failed("preview", code, details), presentationProject: null };
  }
  if (newAgent && worktree?.kind === "cloud" && providerId === "codex") {
    const { selectCloudEnvironment } = await import("./run-cloud-environments.mjs");
    const choice = await selectCloudEnvironment(worktree.environmentId, {
      backend, requestBackend, executionProfile, projectId: project.projectId, projectPath, implicitProject,
    });
    if (choice.error) return { report: failed("preview", "agent_spawn_request_invalid",
      { disposition: "terminal", message: choice.error }), presentationProject: null };
    worktree = { kind: "cloud", ...choice };
  }
  // An older backend can't be told, and starts the agent as a person's.
  const unattended = nobodyThere && newAgent &&
    backend?.profile?.expected?.capabilities?.includes(AGENT_SPAWN_UNATTENDED_CAPABILITY) === true;
  const fixedAccount = !appSelected || noRecovery;
  const place = placeChoice && await import("./run-place.mjs");
  const spawn = (selectedPreference, action = "preview", prepared) => collectAgentSpawnQuery({
    action,
    previewWait,
    notifyBatchMs,
    newAgent,
    unattended,
    startedByAgent,
    implicitProject,
    projectId: project.projectId,
    projectPath,
    providerId: prepared?.providerId ?? providerId,
    agentName,
    agentNameSupplied,
    worktree, baseCommitSha: place?.worktreeBase(placeChoice),
    permissionOverride: automatic ? permissionOverride ?? "require_approvals" : permissionOverride,
    handOff,
    model: prepared?.model ?? model,
    workLevel: prepared ? undefined : workLevel,
    effort: workLevel && prepared ? prepared.effort : effort,
    executionProfile: prepared?.executionProfile ?? executionProfile,
    explicitAccount,
    accountChoice: action === "preview" && executionProfile
      ? fixedAccount ? "fixed" : "app_selected" : undefined,
    interactionPreference: notifyBatchMs === undefined ? selectedPreference : "native_cli",
    parent,
    sendDelivery,
    setupCommand,
    includePresentationProject: includePresentationProject || Boolean(issue && backend.profile?.transport.kind === "local"),
    prompt,
    idempotencyKey,
    backend,
    deadlineMs,
    requestBackend,
    resolvePermissionOrigin: action !== "preview",
    verbose,
  });
  let planned = await spawn(interactionPreference);
  // A refused plan records nothing, so the same key can ask the backend for
  // its default interface: the provider's chat runtime when it has one.
  const refusal = !automatic && notifyBatchMs === undefined && chatFallback && interactionPreference === "native_cli" && setupCommand === undefined
    ? terminalOnlyRefusal(planned)
    : null;
  if (refusal) planned = await spawn(undefined);
  const interactionFallback = refusal
    ? { from: "native_cli", to: "structured_protocol", reasonCode: refusal }
    : undefined;
  const { presentationProject, ...previewReport } = planned;
  if (agentSpawnQueryExitCode(previewReport) !== 0 || !previewReport.receipt) {
    return { report: previewReport, presentationProject: null, interactionFallback };
  }
  if (automatic && (sendDelivery || notifyBatchMs !== undefined)) {
    const problem = await sendDeliveryUnsupported({ providerId: previewReport.receipt.plan.request.providerId,
      sendDelivery, notifyBatchMs, backend, deadlineMs });
    if (problem) {
      const { code, ...details } = problem;
      return { report: failed("preview", code, { disposition: "terminal", ...details }), presentationProject: null };
    }
  }
  if (runtime === "chat" && plannedInteractionProfile(previewReport.receipt) !== "structured_protocol") {
    return {
      report: failed("preview", "agent_run_chat_runtime_unavailable", {
        disposition: "terminal",
        message: `The execution host has no chat runtime for ${providerId} with these options, so nothing was started. ` +
          "Retry with --runtime terminal to start a terminal session instead.",
      }),
      presentationProject: null,
      interactionFallback,
    };
  }
  // The planned Run records these before its child can act; the same
  // command retries a plan that stopped here.
  for (const fact of recordBeforeStart) {
    let recorded;
    try {
      recorded = await fact.record(previewReport.receipt);
    } catch (error) {
      recorded = { error: error?.code === "runs_response_invalid" ? { code: error.code, message: error.message }
        : backendRequestFailure(error, backend?.profile) };
    }
    if (recorded.error) {
      const { code, message, ...details } = recorded.error;
      return {
        report: failed("preview", code, { ...details,
          message: `The Run was planned but not started: the backend did not record its ${fact.what} ` +
            `(${details.remoteCode ?? message ?? code}). Retry the same command with the same --idempotency-key.` }),
        presentationProject: null,
        interactionFallback,
      };
    }
  }

  if (parentSource === "explicit" && agentNameSupplied) {
    await claimPlannedName({ backend, requestBackend: requestBackend ?? performBackendProfileRequest,
      agentId: previewReport.receipt.plan.agentId, name: agentName });
  }

  // This computer records the Run before its child can act, so that the
  // child's first result finds it (#1799). Without the record, no result of
  // the Run reaches the agent that starts it.
  // A retry can have a client on just one side. Only register a caller
  // named by this computer and confirmed by the recorded plan.
  const { receipt, accountNotice } = previewReport;
  const request = receipt.plan.request;
  const callerClient = validSpawnParentClient(parent);
  const linked = callerClient && request.parentClient;
  let missingRoute;
  let recordedLocalParent;
  if (linked) {
    const { operationId, plan: { agentId } } = previewReport.receipt;
    const recorded = await recordRun({
      profileId: backend.profile.id,
      caller: { agentId: parent.agentId },
      run: { operationId, agentId },
    });
    if (recorded?.clientId !== parent.clientId || recorded.agentId !== parent.agentId) {
      missingRoute = "unrecorded";
    } else {
      recordedLocalParent = { agentId: recorded.agentId };
      if (backend.profile.transport.kind === "ssh" && await messagesFrom(backend.profile.id) === false) {
        missingRoute = "messages_off";
      }
    }
  } else if (callerClient || parentSource === "unlinked_agent") {
    missingRoute = request.parentClient ? "unconfirmed" : "no_parent";
  }

  // Said before the start makes a worktree, and kept in the report.
  const checkLead = accountNotice?.reason === "limit" && (request.parentAgent || request.parent) &&
    request.executionProfile.reference_id !== executionProfile.reference_id;
  const accountWarning = (shared) => launchAccountWarning(previewReport, executionProfile, fixedAccount, shared);
  const gemini = request.providerId === "gemini";
  // The extension check runs alongside the start. It never gates an apply.
  // For Gemini, only the extension advisory waits; any account-limit warning
  // still runs before the worktree is created and stays in the report on failure.
  const checking = readHostWarnings({ backend, requestBackend, receipt, deadlineMs, unattended,
    accountWarning: checkLead && !gemini ? accountWarning : undefined });
  // Observe rejection immediately, even when apply fails or returns early.
  const deferred = gemini && checking.catch(() => []);
  const hostWarnings = deferred ? [] : await checking;
  if (missingRoute) {
    const follow = dureCommandLine(["wait", receipt.plan.agentId, "--backend", backend.profile.id]);
    const message = missingRoute === "messages_off"
      ? `Ask the person here to run \`${enableMessagesCommand(backend.profile.id)}\` to receive results, or follow the worker with \`${follow}\`.`
      : missingRoute === "unconfirmed"
        ? `If results don't arrive, follow the worker with \`${follow}\`.`
        : `Results can't reach you automatically, so follow the worker with \`${follow}\`.`;
    hostWarnings.push({ code: "run_parent_unreachable", cause: missingRoute, message });
  }
  if (accountNotice && (!checkLead || gemini) && !place?.placeSaysAccount(placeChoice, accountNotice)) hostWarnings.unshift(accountWarning(false));
  if (place && !automatic) hostWarnings.unshift({ code: "place_chosen", cause: placeChoice.destination.kind, message: place.placeLine(placeChoice, previewReport) });
  const assignment = issue && await (await import("./run-issue.mjs")).prepareIssue({
    issue, root: presentationProject?.root, backend, requestBackend, registry, deadlineMs, warn,
  });
  for (const { message } of hostWarnings) warn(`${message}\n`);

  const started = newAgent ? await spawn(refusal ? undefined : interactionPreference, "apply",
    request) : await collectAgentSpawnQuery({
    action: "apply",
    operationId: previewReport.receipt.operationId,
    planToken: previewReport.receipt.plan.planToken,
    expectedLastSequence: previewReport.receipt.lastSequence,
    prompt,
    backend,
    deadlineMs,
    requestBackend,
    verbose,
  });
  if (deferred && started.receipt?.state === "succeeded") {
    for (const warning of await deferred) {
      hostWarnings.push(warning);
      warn(`${warning.message}\n`);
    }
  }
  const report = hostWarnings.length > 0 ? { ...started, hostWarnings } : started;
  if (previewReport.providerNotice && report.receipt?.state === "succeeded") {
    report.providerNotice = previewReport.providerNotice;
    const line = providerLine(report.receipt.plan.request, report.providerNotice, hostName(backend.profile)) +
      (place ? " Cloud currently requires a named provider." + place.worktreeLine(receipt, placeChoice.destination.why) : "");
    if (placeChoice) report.hostWarnings = [{ code: "place_chosen", cause: "here", message: line }, ...hostWarnings];
    if (!json) warn(line + "\n");
  }
  if (assignment) report.issue = await assignment(report, generatedKey);
  // The agent of this computer that started the Run is introduced to that
  // backend only now that it started there (#1799).
  if (report.receipt?.state === "succeeded" && linked) {
    const introduced = await introduce({ profileId: backend.profile.id, caller: { agentId: parent.agentId } });
    if (!introduced) {
      warn("This computer could not confirm the parent introduction. With the default message scope, " +
        "dure send --to-client --parent may not reach you. Read the agent's answer with " +
        dureCommandLine(["runs", "response", report.receipt.plan.agentId, "--backend", backend.profile.id]) + ".\n");
    }
  }
  return {
    report,
    presentationProject: presentationProject ?? null,
    interactionFallback,
    ...(recordedLocalParent ? { recordedLocalParent } : {}),
  };
}

/** `dure run` exits 4 when the start was made but waits, mostly for a person.
 * A caller must not take it for a start that failed and make another. */
const RUN_WAITS_EXIT_CODE = 4;

export function agentRunExitCode(report) {
  const exitCode = agentSpawnQueryExitCode(report);
  return exitCode === 1 && startWaits(report.receipt) ? RUN_WAITS_EXIT_CODE : exitCode;
}

/** A project root can also be another project or the same path on a server. */
export function worksInCallerCheckout({ place, receipt, source }) {
  if (source?.transport !== "local" || place?.kind !== "project" || receipt?.state !== "succeeded" ||
      receipt.plan.request.worktree.kind !== "project_root") return false;
  const fromRoot = relative(place.path, process.cwd());
  return !isAbsolute(fromRoot) && fromRoot.split(sep)[0] !== "..";
}

/** A Run's report as `dure run` prints it: its receipt, what to do about a
 * login or first-run question that stopped it, then where its pane opened
 * (`presentation`) and a failed `registration` in the app's Agent list, when
 * there is one. */
export function formatAgentRun(report, { presentation, registration } = {}) {
  const profileId = report.source?.profileId;
  const backendArgs = profileId && profileId !== "local" ? ["--backend", profileId] : [];
  const agentId = report.receipt?.plan?.agentId;
  return [
    formatRunReceipt(report),
    worksInCallerCheckout(report) && `Works in your checkout, ${report.place.path}. For its own: --worktree.`,
    report.namesakes && launchNamesakeLine(report.namesakes),
    runReceiptGuidance(report, presentation),
    presentation && formatRunPresentation(presentation),
    ...(presentation?.state !== "opened" && report.receipt?.state === "succeeded"
      ? terminalApprovalLines(report.receipt.plan.request.providerId, report.receipt.plan.request.permissionMode) : []),
    registration?.state === "failed" && agentId && `registration\tfailed (${registration.error.code}); inspect with ` +
      dureCommandLine(["runs", "show", shortId(agentId), ...backendArgs]) +
      (!presentation || presentation.state === "headless"
        ? `, or open with ${dureCommandLine(["runs", "open", shortId(agentId), ...backendArgs])} --space <space-id>`
        : ""),
  ].filter(Boolean).join("\n");
}
