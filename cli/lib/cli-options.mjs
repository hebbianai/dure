import { commandUsage, formatGroupHelp, hasCommand } from "./command-help.mjs";
import { WORKFLOW_COMMANDS } from "./workflow-commands-help.mjs";
import { classifyMessageArgs, isHelpFlag, misplacedMessageOption, unknownMessageFlag } from "./message-arguments.mjs";

// Each spelling maps to the number of argv values it consumes. Only a new
// plan takes launch settings. Apply and status address an existing plan.
const outputOptions = {
  "--backend": 1, "--deadline-ms": 1, "--verbose": 0, "--json": 0, "--help": 0, "-h": 0,
};
const planOptions = {
  ...outputOptions,
  "--project": 1, "-p": 1, "--path": 1, "--provider": 1, "--name": 1,
  "--worktree": 1, "--no-worktree": 0, "--base-commit": 1, "--branch": 1,
  "--setup-command": 1, "--account": 1, "--model": 1, "--effort": 1,
  "--permission-override": 1, "--skip-permissions": 0, "--parent": 1,
  "--parent-workspace": 1, "--no-parent": 0, "--idempotency-key": 1, "--prompt-file": 1,
};
const launchOptions = {
  ...planOptions,
  "--no-recovery": 0, "--ephemeral": 0, "--runtime": 1, "--send-delivery": 1, "--space": 1, "--notify": 1,
};
export const RUN_OPTIONS = {
  ...launchOptions,
  "--issue": 1, "--hand-off": 0, "--reporter": 1,
  "--cloud": 0, "--cloud-if-possible": 0, "--here": 0, "--push": 0, "--no-push": 0, "--env": 1, "--list-environments": 0, "--lead": 0, "--merge-policy": 1,
};
export const SPAWN_OPTIONS = {
  ...launchOptions,
  "--reuse": 0, "--reuse-session": 0, "--agent": 1, "-a": 1, "--prompt": 1, "--window-label": 1,
};
export const SPAWN_ACTION_OPTIONS = {
  preview: { ...planOptions, "--prompt": 1 },
  apply: {
    ...outputOptions, "--operation-id": 1, "--plan-token": 1, "--expected-sequence": 1,
    "--prompt": 1, "--prompt-file": 1,
  },
  status: { ...outputOptions, "--operation-id": 1, "--idempotency-key": 1 },
};

export function parseLaunchArgs(command, args) {
  const opts = parseOpts(args, { run: true });
  const action = opts.rest[0];
  const plannedSpawn = command === "spawn" && opts.literalStart !== 0 && Object.hasOwn(SPAWN_ACTION_OPTIONS, action);
  const options = plannedSpawn ? SPAWN_ACTION_OPTIONS[action] : command === "run" ? RUN_OPTIONS : SPAWN_OPTIONS;
  // parseOpts leaves help in rest, even after an option expecting a value.
  if (opts.rest.slice(0, opts.literalStart).some(isHelpFlag)) return { help: true, plannedSpawn };
  // Check the original argv, including options parseOpts consumes for other commands.
  const { outcome, token } = classifyMessageArgs(args, {
    options, leadingPositionals: plannedSpawn ? 1 : 0, rejectUnknown: true,
  });
  if (outcome === "error") return { error: misplacedMessageOption(token) };
  if (outcome === "unknown") {
    if (command === "spawn" && Object.hasOwn(RUN_OPTIONS, token) && !Object.hasOwn(SPAWN_OPTIONS, token)) {
      return { error: `${token} is an option of dure run, not of dure spawn.` };
    }
    return { error: unknownMessageFlag(token, Object.keys(options), plannedSpawn ? null : "prompt") };
  }
  if (opts.reporters && (!opts.handOff || opts.reporters.some((id) => !id || id.startsWith("-")) || opts.reporters.length > 32)) {
    return { error: "Use --reporter AGENT with --hand-off for each agent reporting on this work (up to 32)." };
  }
  if (opts.handOff && (opts.noParent || opts.parent !== undefined || opts.parentWorkspace !== undefined ||
      opts.skipPermissions || opts.permissionOverride !== undefined || opts.lead || opts.cloud || opts.cloudIfPossible ||
      opts.listEnvironments || opts.setupCommand !== undefined || opts.mergePolicy !== undefined || opts.projectSpecified)) {
    return { error: "Hand off from your agent in the checkout or use --path. The worker reports to you and asks for its own approvals." };
  }
  if (opts.issue !== undefined && (!/^[1-9]\d*$/.test(opts.issue) || !Number.isSafeInteger(Number(opts.issue)))) {
    return { error: "--issue needs one positive issue number." };
  }
  return { opts, plannedSpawn };
}

/** Only an omitted option may generate a fresh key. Each command keeps its own error format. */
export function checkedIdempotencyKey(value, fail = (message) => { throw new Error(message); }) {
  if (value === "") return fail("--idempotency-key needs a nonempty key. A key can't begin with --.", 2);
  return value;
}

// Commands that read their own options use the same words for shared flags.
// A command can supply a more specific meaning (e.g. a worktree path).
const VALUE_NAMES = {
  "--backend": "a backend profile ID", "-n": "a number of lines", "--lines": "a number of lines",
  "--hide-provider": "a provider ID", "--provider": "a provider ID", "--account": "an account ID or default",
  "--project": "a project name or ID", "-p": "a project name or ID", "--path": "a folder path",
  "--agent": "an agent name or ID", "-a": "an agent name or ID", "--name": "a name", "--agent-name": "a name",
  "--workspace": "a workspace ID", "--space": "a Space name or ID", "--space-id": "a Space ID",
  "--parent": "a parent agent or session ID", "--parent-workspace": "a workspace ID",
  "--from-session": "a session ID", "--strict-session": "a session ID", "--existing-session": "a session ID",
  "--env": "an environment name, ID or default", "--runtime": "a runtime", "--worktree": "a worktree name",
  "--branch": "a branch name", "--base-commit": "a commit", "--setup-command": "a command",
  "--model": "a model name", "--effort": "an effort level", "--notify": "a notification mode",
  "--permission-override": "a permission mode", "--permission-mode": "a permission mode",
  "--send-delivery": "a delivery mode", "--merge-policy": "a merge policy", "--issue": "an issue number",
  "--reporter": "an agent", "--prompt": "prompt text", "--prompt-file": "a path or - for stdin",
  "--deadline-ms": "a deadline in milliseconds", "--probe-budget-ms": "a budget in milliseconds",
  "--cache-ms": "a duration in milliseconds", "--timeout-ms": "a timeout in milliseconds",
  "--timeout": "a timeout in seconds", "--cursor": "a cursor", "--window-label": "a window label",
  "--repo": "a repository path", "--cwd": "a directory", "--install-root": "a folder path",
  "--cron": "a cron expression", "--timezone": "a time zone", "--expected-revision": "a revision number",
  "--expected-operation-id": "an operation ID", "--operation-id": "an operation ID", "--plan-token": "a plan token",
  "--expected-sequence": "a sequence number", "--binding-generation": "a generation number",
  "--credential-generation": "a generation number", "--credential-reference": "a credential reference",
  "--transport-ref": "a transport reference", "--metadata-json": "JSON metadata", "--idempotency-key": "a nonempty key",
  "--task": "a task ID", "--dispatch": "a dispatch ID", "--generation": "a generation number",
  "--file": "a file path", "--result": "result text", "--summary": "summary text", "--instructions": "instructions",
  "--target-panel-id": "a panel ID", "--conversation-id": "a conversation ID", "--desktop-id": "a desktop ID",
  "--contact": "contact details", "--require": "a comma-separated list of checks",
  "--objective": "objective text", "--detail": "details", "--status": "a status", "--request-id": "a request ID",
  "--reply-to": "a message number", "--mention": "an agent name or ID", "--last": "a message count from 1 to 50",
  "--sign-in": "a sign-in ID", "--code": "a code", "--dir": "a directory name", "--hours": "a number of hours",
  "--recipe": "a recipe ID", "--digest": "a SHA256 digest", "--note": "note text", "--observations": "JSON observations",
  "--option": "a label", "--field": "a label or LABEL=VALUE", "--withdraw": "a message number",
  "--replaces": "a message number", "--decisions-read": "a decision number", "--otherwise": "text",
  "--by": "a time", "--in": "a duration", "--id": "an ID", "--revision": "a revision number",
  "--groups": "a JSON array", "--go-on-with": "a JSON array", "--accounts": "a JSON array",
  "--host": "an app SSH host ID", "--hostname": "a hostname", "--user": "an SSH user", "--port": "an SSH port number",
  "--forward": "a port from 1 to 65535", "--stop": "a port from 1 to 65535", "--identity-file": "a key file path",
  "--fingerprint": "a SHA256 host key fingerprint", "--args-json": "a JSON object",
  "--expected-episode": "the episode number from dure client unopened get",
  "--reference-panel-id": "a panel ID", "--direction": "below or right", "--target": "a target ID",
  "--from-space-id": "a Space ID", "--profile": "a backend profile ID", "--section": "a section name",
  "--pid": "a process ID", "--display": "a display number", "--app": "an app name", "--text": "text",
  "--key": "a key", "--to": "a recipient", "--from": "a sender",
  "--body": "message text", "--subject": "a subject", "--type": "a type", "--title": "a title",
  "--spec": "a specification", "--deps": "dependencies", "--assignee": "an assignee", "--question": "a question",
  "--options": "a list of options", "--resolution": "a resolution", "--types": "a list of types",
  "--projection": "a projection", "--enabled": "true or false", "--continue-after-reset": "true or false",
};

export function missingOptionValue(option, value = VALUE_NAMES[option]) {
  if (option === "--kind") return "--kind takes bug, idea or other.";
  return `${option} needs ${value ?? "a value"}.`;
}

/** Some options already have a command-specific refusal (including its
 * status or JSON report). Let those validators handle the missing value. */
export function checkMissingValue(command, opts, fail) {
  const flag = opts.missingValue;
  if (!flag || command === "feedback") return;
  if (command === "run" || command === "spawn") {
    if (flag === "--prompt-file" || flag === "--merge-policy" && opts.lead) return;
    if (flag === "--env") return fail(missingOptionValue(flag), 2);
  }
  if (flag === "--idempotency-key" && (command === "schedule" || command === "schedules")) return;
  if (flag === "--strict-session" && (command === "whoami" || command === "name") && opts.json) return;
  if (flag === "--projection" && command === "perf") return;
  fail(missingOptionValue(flag));
}

/** Shared CLI options preserve all positional arguments after --. */
export function parseOpts(args, { run = false } = {}) {
  const opts = {
    follow: false,
    lines: 0,
    enter: true,
    worktree: undefined,
    worktreeSpecified: false,
    idle: false,
    project: "",
    projectSpecified: false,
    agent: "",
    name: "",
    prompt: "",
    timeout: 0,
    rest: [],
  };
  let i = 0;
  // Never let a value-taking option swallow a trailing --help / -h (#2100).
  const take = (fallback = undefined) => {
    const next = args[i + 1];
    if (next === "-h" || next === "--help") return fallback;
    // Keep parsing side-effect free. The entry point also reads options to
    // identify hooks, and each command owns its error stream and status.
    if (next === undefined) opts.missingValue = args[i];
    i += 1;
    return next ?? fallback;
  };
  for (; i < args.length; i++) {
    const a = args[i];
    if (a === "--") {
      opts.literalStart = opts.rest.length;
      opts.rest.push(...args.slice(i + 1));
      break;
    }
    if (a === "-f" || a === "--follow") opts.follow = true;
    else if (a === "-n" || a === "--lines") {
      opts.linesSpecified = true;
      opts.lines = parseInt(take(), 10) || 0;
    }
    else if (a === "--no-enter") opts.enter = false;
    else if (run && a === "--hand-off") opts.handOff = true;
    else if (run && a === "--reporter") (opts.reporters ??= []).push(take(""));
    else if (run && a === "--issue") {
      const value = take("");
      opts.issue = opts.issue === undefined ? value : "";
    }
    else if (run && a === "--cloud") opts.cloud = true;
    else if (run && a === "--cloud-if-possible") opts.cloudIfPossible = true;
    else if (run && a === "--here") opts.here = true;
    else if (run && (a === "--push" || a === "--no-push")) (opts.push ??= new Set()).add(a);
    else if (run && a === "--list-environments") opts.listEnvironments = true;
    else if (run && a === "--env") opts.environmentId = take("");
    else if (a === "--no-worktree") {
      opts.worktreeSpecified = true;
      opts.worktree = false;
    }
    else if (a === "--worktree") {
      opts.worktreeSpecified = true;
      opts.worktree = take();
    }
    else if (a === "--base-commit") opts.baseCommit = take();
    else if (a === "--credential-reference") opts.credentialReference = take();
    else if (a === "--credential-generation") opts.credentialGeneration = take();
    else if (a === "--branch") opts.branch = take();
    else if (a === "--setup-command") opts.setupCommand = take();
    else if (a === "--runtime") opts.runtime = take("");
    else if (a === "--send-delivery") opts.sendDelivery = take("");
    else if (a === "--skip-permissions") opts.skipPermissions = true;
    else if (a === "--lead") opts.lead = true;
    else if (a === "--parent") opts.parent = take("");
    else if (a === "--parent-workspace") opts.parentWorkspace = take("");
    else if (a === "--no-parent") opts.noParent = true;
    else if (a === "--no-recovery") opts.noRecovery = true;
    else if (a === "--ephemeral") opts.ephemeral = true;
    else if (a === "--notify") opts.notify = take("");
    else if (a === "--merge-policy") opts.mergePolicy = take("");
    else if (a === "--permission-override") opts.permissionOverride = take("");
    else if (a === "--idle") opts.idle = true;
    else if (a === "--project" || a === "-p") {
      opts.projectSpecified = true;
      opts.project = take();
    }
    else if (a === "--path") {
      opts.pathSpecified = true;
      opts.path = take();
    }
    else if (a === "--agent" || a === "-a") {
      opts.agentSpecified = true;
      opts.agent = take();
    }
    else if (a === "--agent-name") opts.agentName = take();
    else if (a === "--from-session") opts.fromSession = take();
    else if (a === "--strict-session") opts.strictSession = take(null);
    else if (a === "--account") opts.account = take("");
    else if (a === "--provider") opts.provider = take();
    else if (a === "--model") opts.model = take("");
    else if (a === "--effort") opts.effort = take("");
    else if (a === "--name") {
      opts.nameSpecified = true;
      opts.name = take();
    }
    else if (a === "--prompt") {
      if (run) opts.promptSpecified = true;
      opts.prompt = take();
    }
    else if (run && a === "--prompt-file") {
      const path = take();
      // A repeated source or a missing path must never start an empty spawn.
      opts.promptFile = opts.promptFile === undefined ? path ?? "" : "";
    }
    else if (a === "--timeout") opts.timeout = parseInt(take(), 10) || 0;
    else if (a === "--timeout-ms") opts.timeoutMs = take();
    else if (a === "--probe-budget-ms") opts.probeBudgetMs = take();
    else if (a === "--cache-ms") opts.cacheMs = take();
    else if (a === "--projection") {
      opts.projectionSpecified = true;
      opts.projection = take();
    }
    else if (a === "--apply") opts.apply = true;
    else if (a === "--to") opts.to = take();
    else if (a === "--from") opts.from = take();
    else if (a === "--body") opts.body = take();
    else if (a === "--subject") opts.subject = take();
    else if (a === "--type") opts.type = take();
    else if (a === "--title") opts.title = take();
    else if (a === "--spec") opts.spec = take();
    else if (a === "--deps") opts.deps = take();
    else if (a === "--status") opts.status = take();
    else if (a === "--assignee") opts.assignee = take();
    else if (a === "--task") opts.task = take();
    else if (a === "--id") opts.id = take();
    else if (a === "--question") opts.question = take();
    else if (a === "--options") opts.options = take();
    else if (a === "--resolution") opts.resolution = take();
    else if (a === "--inject") opts.inject = true;
    else if (a === "--unread") opts.unread = true;
    else if (a === "--wait") opts.wait = true;
    else if (a === "--types") opts.types = take();
    else if (a === "--all") opts.all = true;
    else if (a === "--cron") opts.cron = take();
    else if (a === "--timezone") opts.timezone = take();
    else if (a === "--expected-revision") opts.expectedRevision = take();
    else if (a === "--only-if-ended") opts.onlyIfEnded = true;
    else if (a === "--wake-after-stop") opts.wakeAfterStop = true;
    else if (a === "--expected-operation-id") opts.expectedOperationId = take("");
    else if (a === "--disabled") opts.disabled = true;
    else if (a === "--enabled") opts.enabled = true;
    else if (a === "--reuse" || a === "--reuse-session") opts.reuse = true;
    else if (a === "--app") opts.app = take();
    else if (a === "--kind") opts.kind = take();
    else if (a === "--contact") opts.contact = take();
    else if (a === "--text") opts.text = take();
    else if (a === "--key") opts.key = take();
    else if (a === "--space") {
      opts.spaceSpecified = true;
      opts.space = take();
    }
    else if (a === "--space-id") opts.spaceId = take();
    // Deprecated compatibility alias; emit both equal fields at the boundary.
    else if (a === "--desktop-id") opts.desktopId = take();
    else if (a === "--target-panel-id") opts.targetPanelId = take();
    else if (a === "--conversation-id") opts.conversationId = take();
    else if (a === "--fresh") opts.fresh = true;
    else if (a === "--permission-mode") opts.permissionMode = take("");
    else if (a === "--plan-token") opts.planToken = take();
    else if (a === "--confirm-restart") opts.confirmRestart = true;
    else if (a === "--share-conversations") opts.shareConversations = true;
    else if (a === "--yes" || a === "-y") opts.yes = true;
    else if (a === "--window-label") opts.windowLabel = take();
    else if (a === "--idempotency-key") {
      const key = args[i + 1]?.startsWith("--") ? "" : take("");
      if (opts.idempotencyKey !== "") opts.idempotencyKey = key;
    }
    else if (a === "--operation-id") opts.operationId = take();
    else if (a === "--expected-sequence") opts.expectedSequence = take();
    else if (a === "--existing-session") opts.existingSessionId = take();
    else if (a === "--binding-generation") opts.bindingGeneration = take();
    else if (a === "--metadata-json") opts.metadataJson = take();
    else if (a === "--cwd") opts.cwd = take();
    else if (a === "--repo") opts.repo = take();
    else if (a === "--workspace") opts.workspace = take();
    else if (a === "--cursor") opts.cursor = take("");
    else if (a === "--deadline-ms") opts.deadlineMs = take();
    else if (a === "--alive") opts.alive = true;
    else if (a === "--all-backends") opts.allBackends = true;
    else if (a === "--hide-provider") {
      if (!opts.hideProvider) opts.hideProvider = [];
      const provider = take();
      if (provider !== undefined) opts.hideProvider.push(provider);
    }
    else if (a === "--global" || a === "-g") opts.global = true;
    else if (a === "--remote") opts.remote = true;
    else if (a === "--approve-global-config") opts.approveGlobalConfig = true;
    else if (a === "--install-root") opts.installRoot = take();
    else if (a === "--transport-ref") opts.transportRef = take();
    else if (a === "--hook-json") opts.hookJson = true;
    else if (a === "--json") opts.json = true;
    else if (a === "--verbose") opts.verbose = true;
    else if (a === "--check") opts.check = true;
    else if (a === "--require") opts.require = take("");
    else if (a === "--backend") {
      opts.backendSpecified = true;
      opts.backend = take();
    }
    else opts.rest.push(a);
  }
  return opts;
}

const WORKFLOW_FIELDS = new Map([
  ["--backend", "backend"], ["--task", "task"], ["--dispatch", "dispatch"], ["--generation", "generation"],
  ["--result", "result"], ["--summary", "summary"], ["--file", "file"], ["--instructions", "instructions"],
  ["--provider", "provider"], ["--idempotency-key", "idempotencyKey"],
]);

/** Workflow accepts only its own options. Duplicate values and unknown
 * options still get the usage of the requested subcommand. */
export function parseWorkflowOpts(args, fail) {
  const usage = () => hasCommand(WORKFLOW_COMMANDS, args[0])
    ? `Usage: ${commandUsage(WORKFLOW_COMMANDS, args[0])}` : formatGroupHelp(WORKFLOW_COMMANDS);
  const opts = { rest: [], json: false, backendSpecified: false, stdin: false };
  for (let index = 0; index < args.length; index++) {
    const argument = args[index];
    const field = WORKFLOW_FIELDS.get(argument);
    if (argument === "--json") opts.json = true;
    else if (argument === "--stdin") {
      if (opts.stdin) fail(usage());
      opts.stdin = true;
    } else if (field) {
      const value = args[++index];
      if (value === undefined) fail(missingOptionValue(argument));
      if (opts[field] !== undefined || value.startsWith("--")) fail(usage());
      opts[field] = value;
      if (field === "backend") opts.backendSpecified = true;
    } else if (argument.startsWith("-")) fail(usage());
    else opts.rest.push(argument);
  }
  return opts;
}
