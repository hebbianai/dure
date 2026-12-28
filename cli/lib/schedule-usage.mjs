// What is wrong with the words of a `dure schedule` command, said in one line
// that names the option and what it takes. The command prints its usage after it.

const oneOf = (values) => (values.length > 1 ? `${values.slice(0, -1).join(", ")} or ${values.at(-1)}` : values[0]);
/** The problem of the first check that is wrong. */
const first = (checks) => checks.find(([wrong]) => wrong)?.[1] ?? null;

/** The options that describe the agent a schedule starts, apart from its
 * model and effort: where it works, as which provider and account, and with
 * which permissions. Each with whether it was given. */
const AGENT_OPTIONS = [
  [(opts) => opts.projectSpecified, () => "--project"], [(opts) => opts.pathSpecified, () => "--path"],
  [(opts) => opts.provider !== undefined, () => "--provider"],
  [(opts) => opts.worktreeSpecified, (opts) => (opts.worktree === false ? "--no-worktree" : "--worktree")],
  [(opts) => Boolean(opts.baseCommit), () => "--base-commit"], [(opts) => Boolean(opts.branch), () => "--branch"],
  [(opts) => Boolean(opts.setupCommand), () => "--setup-command"],
  [(opts) => Boolean(opts.credentialReference), () => "--credential-reference"],
  [(opts) => Boolean(opts.credentialGeneration), () => "--credential-generation"],
  [(opts) => Boolean(opts.skipPermissions), () => "--skip-permissions"],
];
const agentOptionsGiven = (opts) => AGENT_OPTIONS.filter(([given]) => given(opts)).map(([, flag]) => flag(opts));

const ONE_SCHEDULE = "needs one schedule ID; dure schedule list shows them.";
const revisionFrom = (scheduleId) => `dure schedule show ${scheduleId} prints the revision.`;

/** The first thing wrong with a `dure schedule` command other than `set` and
 * `prune`, or null. `action` is the command as the backend names it, `sub`
 * as it was typed, and `prompt` what the command read as the prompt. */
export function scheduleUsageProblem(opts, { action, sub, scheduleId, expectedRevision, prompt, positionalPrompt, sendsToAgent }) {
  const creating = action === "put";
  const projectRoot = [[opts.baseCommit, "--base-commit"], [opts.branch, "--branch"], [opts.setupCommand, "--setup-command"]]
    .filter(([given]) => Boolean(given)).map(([, flag]) => flag);
  const newAgent = [...agentOptionsGiven(opts), ...(opts.model === undefined ? [] : ["--model"]), ...(opts.effort === undefined ? [] : ["--effort"])];
  return first([
    [!["put", "list", "show", "delete", "occurrences", "run_once", "inspect"].includes(action), "Unknown schedule command."],
    [creating && Boolean(opts.prompt) && Boolean(positionalPrompt), "Give the prompt once: with --prompt or as text."],
    [sendsToAgent && !opts.agent, "--agent needs an agent's name or ID; dure ls shows them."],
    [sendsToAgent && newAgent.length > 0,
      `--agent sends the prompt to an agent that exists, so it takes no ${oneOf(newAgent)}: those describe a new one.`],
    [creating && opts.worktreeSpecified && opts.worktree !== false,
      "A schedule makes a new worktree for each run, so it takes no --worktree NAME; --no-worktree runs in the project's folder instead."],
    [creating && opts.worktree === false && projectRoot.length > 0,
      `--no-worktree runs in the project's folder, so it takes no ${oneOf(projectRoot)}.`],
    [creating && opts.projectSpecified && opts.pathSpecified, "--project and --path both select the project: give one."],
    [creating && opts.projectSpecified && !opts.project, "--project needs a project's name or ID; dure projects list shows them."],
    [creating && opts.pathSpecified && !opts.path, "--path needs a directory."],
    [Boolean(opts.credentialReference) !== Boolean(opts.credentialGeneration),
      "--credential-reference and --credential-generation go together: give both or neither."],
    [creating && !opts.cron, '--cron "M H D M W" is needed: it says when the schedule runs.'],
    [creating && !prompt, "Give the prompt: as text after the options, or with --prompt."],
    [action === "list" && opts.rest.length !== 1, "dure schedule list takes only options."],
    [["show", "delete", "run_once"].includes(action) && (opts.rest.length !== 2 || !scheduleId), `dure schedule ${sub} ${ONE_SCHEDULE}`],
    [["delete", "run_once"].includes(action) && expectedRevision === undefined, `--expected-revision N is needed: ${revisionFrom(scheduleId)}`],
    [action === "occurrences" && opts.rest.length > 2, "dure schedule runs takes one schedule ID at most."],
    [action === "inspect" && opts.rest.length !== 2, "dure schedule inspect needs one run key; dure schedule runs shows them."],
  ]);
}

/** The first thing wrong with a `dure schedule set`, or null. `changes` is
 * what the command read as the fields to change. */
export function scheduleSetProblem(opts, { scheduleId, expectedRevision, changes }) {
  const fixed = [...(opts.id === undefined ? [] : ["--id"]), ...(opts.agentSpecified ? ["--agent"] : []), ...agentOptionsGiven(opts)];
  return first([
    [opts.rest.length !== 2 || !scheduleId, `dure schedule set ${ONE_SCHEDULE}`],
    [!Number.isSafeInteger(expectedRevision) || expectedRevision < 1,
      `--expected-revision N is needed, a whole number from 1: ${revisionFrom(scheduleId)}`],
    [Boolean(opts.enabled) && Boolean(opts.disabled), "--enabled and --disabled say opposite things: give one."],
    [fixed.length > 0,
      `set doesn't change ${oneOf(fixed)}: a schedule keeps its ID, and the agent it starts or sends to. Create another schedule for that.`],
    [Object.keys(changes).length === 0, "Say what to change: --enabled, --disabled, --cron, --timezone, --name, --prompt, --model or --effort."],
  ]);
}
