import { randomUUID } from "node:crypto";
import { commandGroupHelp, commandUsage, hasCommand, unknownCommand } from "./command-help.mjs";
import { SCHEDULE_COMMANDS } from "./schedule-commands-help.mjs";

export const SCHEDULE_MESSAGE_OPTIONS = {
  "--id": 1, "--name": 1, "--project": 1, "-p": 1, "--path": 1, "--provider": 1,
  "--cron": 1, "--timezone": 1, "--model": 1, "--effort": 1, "--no-worktree": 0,
  "--base-commit": 1, "--credential-reference": 1, "--credential-generation": 1,
  "--expected-revision": 1, "--disabled": 0, "--idempotency-key": 1, "--prompt": 1,
  "--skip-permissions": 0, "--backend": 1, "--json": 0, "--help": 0, "-h": 0,
};

const subcommandUsage = (name) => `Usage: ${commandUsage(SCHEDULE_COMMANDS, name)}`;

export async function runScheduleCli(_sub, opts, { backendProfileQueryContext, backendProjectPathSelector, fail, removeAgent }) {
  const help = commandGroupHelp(SCHEDULE_COMMANDS, opts.rest.slice(0, opts.literalStart));
  if (help !== undefined) {
    process.stdout.write(`${help}\n`);
    return;
  }
  const sub = opts.rest[0];
  if (!hasCommand(SCHEDULE_COMMANDS, sub)) fail(unknownCommand(SCHEDULE_COMMANDS, sub));
  if (sub === "prune") {
    await runSchedulePrune(opts, { backendProfileQueryContext, fail, removeAgent });
    return;
  }
  const action =
    sub === "create" || sub === "put"
      ? "put"
      : sub === "runs"
        ? "occurrences"
        : sub === "run-once" ? "run_once" : sub;
  if (action === "set") {
    await runScheduleSet(opts, { backendProfileQueryContext, fail });
    return;
  }
  const explicitScheduleId = action === "put" ? opts.id : opts.rest[1];
  const scheduleId =
    action === "put"
      ? explicitScheduleId ||
        `schedule-${randomUUID().replaceAll("-", "").slice(0, 12)}`
      : action === "inspect" ? undefined : explicitScheduleId;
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
    (action === "list" && opts.rest.length !== 1) ||
    (action === "show" && (opts.rest.length !== 2 || !scheduleId)) ||
    (["delete", "run_once"].includes(action) &&
      (opts.rest.length !== 2 || !scheduleId || expectedRevision === undefined)) ||
    (action === "occurrences" && opts.rest.length > 2) ||
    (action === "inspect" && opts.rest.length !== 2) ||
    (Boolean(opts.credentialReference) !== Boolean(opts.credentialGeneration));
  if (invalid) fail(subcommandUsage(sub));

  const idempotencyKey = action === "inspect" ? opts.rest[1] : ["put", "delete", "run_once"].includes(action)
    ? opts.idempotencyKey ||
      `schedule-${action}-${randomUUID().replaceAll("-", "").slice(0, 12)}`
    : undefined;
  if (action !== "inspect") announceRetryKey(idempotencyKey, opts);
  const { collectScheduleCommand, errorReport } = await import("./schedule-client.mjs");
  const { wholeProjectId } = await import("./project-selector.mjs");
  const backend = await backendProfileQueryContext(opts);
  // A project as people type it (project-selector.mjs); the schedule names its whole ID.
  const project = action === "put" && opts.projectSpecified ? await wholeProjectId(opts.project, { backend }) : {};
  const report = project.error ? errorReport(action, project.error.code, Date.now(), 0, project.error) : await collectScheduleCommand({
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
    projectId: project.projectId,
    projectPath:
      action === "put" && !opts.projectSpecified
        ? backendProjectPathSelector(opts, backend, true)
        : undefined,
    providerId: action === "put" ? opts.provider || "claude" : undefined,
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
  const fixedFieldOption =
    opts.id !== undefined ||
    opts.projectSpecified ||
    opts.pathSpecified ||
    opts.provider !== undefined ||
    opts.worktreeSpecified ||
    Boolean(opts.baseCommit || opts.branch || opts.setupCommand) ||
    Boolean(opts.credentialReference || opts.credentialGeneration) ||
    Boolean(opts.skipPermissions);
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
  const idempotencyKey = opts.idempotencyKey ||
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

/** `prune` lists a schedule's idle Runs; with --yes it stops each one. */
async function runSchedulePrune(opts, { backendProfileQueryContext, fail, removeAgent }) {
  const scheduleId = opts.rest[1];
  if (opts.rest.length !== 2 || !scheduleId) fail(subcommandUsage("prune"));
  const { collectSchedulePrune, formatSchedulePrune, schedulePruneExitCode } = await import("./schedule-prune.mjs");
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
