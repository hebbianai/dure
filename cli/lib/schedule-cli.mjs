import { createHash, randomUUID } from "node:crypto";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { commandGroupHelp, commandUsage, hasCommand, unknownCommand } from "./command-help.mjs";
import { classifyMessageArgs, misplacedMessageOption, unknownMessageFlag } from "./message-arguments.mjs";
import { SCHEDULE_COMMANDS } from "./schedule-commands-help.mjs";

const EDIT_OPTIONS = {
  "--name": 1, "--cron": 1, "--timezone": 1, "--model": 1, "--effort": 1,
  "--expected-revision": 1, "--disabled": 0, "--idempotency-key": 1, "--prompt": 1,
  "--backend": 1, "--json": 0, "--help": 0, "-h": 0,
};
const SCHEDULE_MESSAGE_OPTIONS = {
  ...EDIT_OPTIONS, "--id": 1, "--project": 1, "-p": 1, "--path": 1, "--provider": 1, "--agent": 1,
  "--base-commit": 1, "--credential-reference": 1, "--credential-generation": 1,
  "--skip-permissions": 0, "--no-worktree": 0,
};

const subcommandUsage = (name) => `Usage: ${commandUsage(SCHEDULE_COMMANDS, name)}`;

/** Whether an option was given that describes the agent a schedule starts,
 * apart from its model and effort: where it works, as which provider and
 * account, and with which permissions. */
const startsAgentOption = (opts) =>
  opts.projectSpecified ||
  opts.pathSpecified ||
  opts.provider !== undefined ||
  opts.worktreeSpecified ||
  Boolean(opts.baseCommit || opts.branch || opts.setupCommand) ||
  Boolean(opts.credentialReference || opts.credentialGeneration) ||
  Boolean(opts.skipPermissions);

/** The agent `selector` names on `backend`, as `{ agentId }`, selected as the
 * other backend commands select one (run-agent-selection.mjs); `{ error }`
 * when it names none or several, or the backend can't be asked or can't send
 * to an agent, which is said before any agent is looked up. `retry` is the
 * command that selects one exact agent. */
async function agentToSendTo(selector, { backend, loadRegistry, retry }) {
  const { backendCapabilityUnsupported, backendRequestFailure, isBackendRequestError } =
    await import("./backend-request-failure.mjs");
  if (backend.error || !backend.profile) return { error: backendRequestFailure(backend.error, backend.profile) };
  const { SCHEDULE_AGENT_TARGET_CAPABILITY } = await import("./schedule-client.mjs");
  const unsupported = backendCapabilityUnsupported(backend, SCHEDULE_AGENT_TARGET_CAPABILITY,
    "send a schedule's prompt to an agent that exists");
  if (unsupported) return { error: unsupported };
  // Before the try: the CLI's refusal to read the Agent list ends the command.
  const registry = loadRegistry();
  try {
    const { performBackendProfileRequest } = await import("./backend-transport.mjs");
    const { resolveRunAgent } = await import("./run-agent-selection.mjs");
    const resolved = await resolveRunAgent({ selector, registry, backend, retry,
      requestBackend: performBackendProfileRequest });
    return resolved.error ? { error: resolved.error } : { agentId: (resolved.run ?? resolved.agent).agentId };
  } catch (error) {
    if (!isBackendRequestError(error)) throw error;
    return { error: backendRequestFailure(error, backend.profile) };
  }
}

/** Why no agent was selected, in words, with each one the selector could mean. */
async function agentRefusalText({ code, message, candidates }) {
  if (!candidates) return message ?? code;
  const { ambiguousSelectionText } = await import("./run-agent-selection.mjs");
  return ambiguousSelectionText({ message, candidates }, "No schedule was saved.");
}

export async function runScheduleCli(args, opts, { backendProfileQueryContext, backendProjectPathSelector, fail, loadRegistry, loadServer }) {
  const sub = opts.rest[0];
  if (sub === "create" || sub === "put") {
    const settings = { options: SCHEDULE_MESSAGE_OPTIONS, leadingPositionals: 1 };
    const first = classifyMessageArgs(args, { ...settings, help: true });
    if (first.outcome === "error") fail(misplacedMessageOption(first.token), 2);
    if (first.outcome !== "help") {
      const literal = classifyMessageArgs(opts.rest, { ...settings, literal: true });
      if (literal.outcome === "error") fail(misplacedMessageOption(literal.token), 2);
    }
  }
  const help = commandGroupHelp(SCHEDULE_COMMANDS, opts.rest.slice(0, opts.literalStart));
  if (help !== undefined) {
    process.stdout.write(`${help}\n`);
    return;
  }
  if (!hasCommand(SCHEDULE_COMMANDS, sub)) fail(unknownCommand(SCHEDULE_COMMANDS, sub));
  if (sub === "prune") {
    await runSchedulePrune(opts, { backendProfileQueryContext, fail, loadServer });
    return;
  }
  const action =
    sub === "create" || sub === "put"
      ? "put"
      : sub === "runs"
        ? "occurrences"
        : sub === "run-once" ? "run_once" : sub;
  if (action === "put" || action === "set") {
    // Check the original words, including flags the shared parser took for other commands.
    const options = action === "put" ? { ...SCHEDULE_MESSAGE_OPTIONS, "-a": 1, "--deadline-ms": 1 }
      : { ...EDIT_OPTIONS, "--enabled": 0, "--deadline-ms": 1 };
    const { outcome, token } = classifyMessageArgs(args, { options, rejectUnknown: true });
    if (outcome === "unknown") {
      const message = unknownMessageFlag(token, Object.keys(options), action === "put" ? "prompt" : null);
      fail(action === "put" ? message : `${message}\n${subcommandUsage("set")}`, 2);
    }
  }
  if (["put", "set", "delete", "run_once"].includes(action)) checkedIdempotencyKey(opts.idempotencyKey, fail);
  if (action === "set") {
    await runScheduleSet(opts, { backendProfileQueryContext, fail });
    return;
  }
  const idempotencyKey = action === "inspect" ? opts.rest[1] : ["put", "delete", "run_once"].includes(action)
    ? opts.idempotencyKey ??
      `schedule-${action}-${randomUUID().replaceAll("-", "").slice(0, 12)}`
    : undefined;
  const explicitScheduleId = action === "put" ? opts.id : opts.rest[1];
  // Replaying a put requires the same schedule ID even when --id was omitted.
  const scheduleId =
    action === "put"
      ? explicitScheduleId ||
        `schedule-${createHash("sha256").update(idempotencyKey).digest("hex").slice(0, 12)}`
      : action === "inspect" ? undefined : explicitScheduleId;
  // `--agent` sends the prompt to an agent that exists instead of starting one.
  const sendsToAgent = action === "put" && Boolean(opts.agentSpecified);
  const positionalPrompt = action === "put" ? opts.rest.slice(1).join(" ") : "";
  const prompt = opts.prompt || positionalPrompt;
  const expectedRevision =
    opts.expectedRevision === undefined
      ? action === "put"
        ? 0
        : undefined
      : Number(opts.expectedRevision);
  const invalid =
    !["put", "list", "show", "delete", "occurrences", "run_once", "inspect"].includes(action) ||
    (action === "put" &&
      ((Boolean(opts.prompt) && Boolean(positionalPrompt)) ||
        (opts.worktreeSpecified && opts.worktree !== false) ||
        (opts.worktree === false && Boolean(opts.baseCommit || opts.branch || opts.setupCommand)) ||
        !opts.cron ||
        !prompt ||
        (opts.projectSpecified && opts.pathSpecified) ||
        (opts.projectSpecified && !opts.project) ||
        (opts.pathSpecified && !opts.path))) ||
    (sendsToAgent &&
      (!opts.agent || startsAgentOption(opts) || opts.model !== undefined || opts.effort !== undefined)) ||
    (action === "list" && opts.rest.length !== 1) ||
    (action === "show" && (opts.rest.length !== 2 || !scheduleId)) ||
    (["delete", "run_once"].includes(action) &&
      (opts.rest.length !== 2 || !scheduleId || expectedRevision === undefined)) ||
    (action === "occurrences" && opts.rest.length > 2) ||
    (action === "inspect" && opts.rest.length !== 2) ||
    (Boolean(opts.credentialReference) !== Boolean(opts.credentialGeneration));
  if (invalid) fail(subcommandUsage(sub));

  if (action !== "inspect") announceRetryKey(idempotencyKey, opts);
  const { collectScheduleCommand, errorReport } = await import("./schedule-client.mjs");
  const { wholeProjectId } = await import("./project-selector.mjs");
  const backend = await backendProfileQueryContext(opts);
  // A project as people type it (project-selector.mjs); the schedule names its whole ID.
  const project = action === "put" && opts.projectSpecified ? await wholeProjectId(opts.project, { backend }) : {};
  // The command again, for one exact agent among several the selector fits.
  const retry = (agentId) => ["schedule", sub, "--agent", agentId, ...(opts.id ? ["--id", opts.id] : []),
    ...(opts.name ? ["--name", opts.name] : []), "--cron", opts.cron,
    ...(opts.timezone ? ["--timezone", opts.timezone] : []), ...(opts.disabled ? ["--disabled"] : []),
    ...(opts.expectedRevision === undefined ? [] : ["--expected-revision", String(opts.expectedRevision)]),
    ...(opts.backendSpecified ? ["--backend", backend.profile.id] : []), ...(opts.json ? ["--json"] : []), "--", prompt];
  const agent = sendsToAgent ? await agentToSendTo(opts.agent, { backend, loadRegistry, retry }) : {};
  if (agent.error && !opts.json) fail(await agentRefusalText(agent.error), 2);
  const refusal = project.error ?? agent.error;
  const report = refusal ? errorReport(action, refusal.code, Date.now(), 0, refusal) : await collectScheduleCommand({
    action,
    scheduleId,
    expectedRevision,
    idempotencyKey,
    name:
      action === "put"
        ? opts.name || explicitScheduleId || "Scheduled run"
        : undefined,
    enabled: action === "put" ? !opts.disabled : undefined,
    expression: action === "put" ? opts.cron : undefined,
    timezone: action === "put" ? opts.timezone || "UTC" : undefined,
    agentId: agent.agentId,
    projectId: project.projectId,
    projectPath:
      action === "put" && !sendsToAgent && !opts.projectSpecified
        ? backendProjectPathSelector(opts, backend, true)
        : undefined,
    providerId: action === "put" && !sendsToAgent ? opts.provider || "claude" : undefined,
    model: action === "put" ? opts.model : undefined,
    effort: action === "put" ? opts.effort : undefined,
    prompt: action === "put" ? prompt : undefined,
    permissionMode:
      action === "put" && opts.skipPermissions
        ? "skip_permissions"
        : undefined,
    ...(action === "put" && opts.worktree === false ? { worktree: { kind: "project_root" } } : {}),
    ...(action === "put" && opts.baseCommit ? { worktree: { kind: "dedicated", baseCommitSha: opts.baseCommit } } : {}),
    ...(action === "put" && opts.credentialReference ? { executionProfile: {
      kind: "credential_reference", reference_id: opts.credentialReference, credential_generation: opts.credentialGeneration,
    } } : {}),
    backend,
    deadlineMs: deadlineOption(opts),
  });
  await writeScheduleReport(report, opts);
}

/** `set` changes the named fields of the current revision; other create options are refused. */
async function runScheduleSet(opts, { backendProfileQueryContext, fail }) {
  const scheduleId = opts.rest[1];
  const expectedRevision =
    opts.expectedRevision === undefined ? undefined : Number(opts.expectedRevision);
  const changes = {
    ...(opts.enabled ? { enabled: true } : {}),
    ...(opts.disabled ? { enabled: false } : {}),
    ...(opts.cron === undefined ? {} : { expression: opts.cron }),
    ...(opts.timezone === undefined ? {} : { timezone: opts.timezone }),
    ...(opts.nameSpecified ? { name: opts.name } : {}),
    ...(opts.prompt ? { prompt: opts.prompt } : {}),
    ...(opts.model === undefined ? {} : { model: opts.model }),
    ...(opts.effort === undefined ? {} : { effort: opts.effort }),
  };
  const fixedFieldOption = opts.id !== undefined || Boolean(opts.agentSpecified) || startsAgentOption(opts);
  if (
    opts.rest.length !== 2 ||
    !scheduleId ||
    !Number.isSafeInteger(expectedRevision) ||
    expectedRevision < 1 ||
    (opts.enabled && opts.disabled) ||
    fixedFieldOption ||
    Object.keys(changes).length === 0
  ) {
    fail(subcommandUsage("set"));
  }
  const idempotencyKey = opts.idempotencyKey ??
    `schedule-set-${randomUUID().replaceAll("-", "").slice(0, 12)}`;
  announceRetryKey(idempotencyKey, opts);
  const { collectScheduleUpdate } = await import("./schedule-client.mjs");
  const report = await collectScheduleUpdate({
    scheduleId,
    expectedRevision,
    idempotencyKey,
    changes,
    backend: await backendProfileQueryContext(opts),
    deadlineMs: deadlineOption(opts),
  });
  await writeScheduleReport(report, opts);
}

async function runSchedulePrune(opts, { backendProfileQueryContext, fail, loadServer }) {
  const [sub, scheduleId] = opts.rest;
  if (opts.rest.length !== 2 || !scheduleId || opts.all || opts.allBackends) fail(subcommandUsage(sub));
  const { collectSchedulePrune, formatSchedulePrune, schedulePruneExitCode } = await import("./schedule-prune.mjs");
  const removeAgent = async (selector, backend, cleanup) => {
    const { collectAgentRemoval } = await import("./agent-remove-command.mjs");
    const target = cleanup ? { agentId: selector, backendId: backend.profile.id, cleanup } : { selector };
    return collectAgentRemoval({ ...target, appServer: loadServer(), resolveBackend: async () => backend });
  };
  const report = await collectSchedulePrune({
    scheduleId,
    apply: Boolean(opts.yes),
    backend: await backendProfileQueryContext(opts),
    deadlineMs: deadlineOption(opts),
    removeAgent,
  });
  process.stdout.write(`${opts.json ? JSON.stringify(report) : formatSchedulePrune(report)}\n`);
  process.exitCode = schedulePruneExitCode(report);
}

function announceRetryKey(idempotencyKey, opts) {
  if (idempotencyKey && !opts.idempotencyKey) {
    process.stderr.write(`Retry key: ${idempotencyKey}\n`);
  }
}

function deadlineOption(opts) {
  return opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs);
}

async function writeScheduleReport(report, opts) {
  const { formatScheduleCommand, scheduleCommandExitCode } = await import("./schedule-client.mjs");
  process.stdout.write(
    `${opts.json ? JSON.stringify(report) : formatScheduleCommand(report)}\n`,
  );
  process.exitCode = scheduleCommandExitCode(report);
}
