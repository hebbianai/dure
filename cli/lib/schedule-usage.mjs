// What is wrong with the words of a `dure schedule` command, said in one line
// that names the option and what it takes. The command prints its usage after it.

import { permissionRefusal } from "./permission-override.mjs";

const oneOf = (values) => (values.length > 1 ? `${values.slice(0, -1).join(", ")} or ${values.at(-1)}` : values[0]);
/** The problem of the first check that is wrong; each is said only when asked for. */
const first = (checks) => checks.find(([wrong]) => wrong)?.[1]() ?? null;

/** The options that describe the agent a schedule starts: where it works, as
 * which provider, account and model, and with which permissions. Each with
 * whether it was given. One that sends to an agent that exists takes none. */
const NEW_AGENT_OPTIONS = [
  [(opts) => opts.projectSpecified, "--project"], [(opts) => opts.pathSpecified, "--path"],
  [(opts) => opts.provider !== undefined, "--provider"], [(opts) => opts.worktreeSpecified, "--no-worktree"],
  [(opts) => Boolean(opts.baseCommit), "--base-commit"],
  [(opts) => Boolean(opts.credentialReference), "--credential-reference"],
  [(opts) => Boolean(opts.credentialGeneration), "--credential-generation"],
  [(opts) => Boolean(opts.skipPermissions), "--skip-permissions"],
  [(opts) => opts.model !== undefined, "--model"], [(opts) => opts.effort !== undefined, "--effort"],
];

/** The options that take a value, with the value each was given. */
const VALUES = [
  ["--agent", "agent"], ["--project", "project"], ["--path", "path"], ["--provider", "provider"], ["--name", "name"],
  ["--id", "id"], ["--cron", "cron"], ["--timezone", "timezone"], ["--model", "model"], ["--effort", "effort"],
  ["--base-commit", "baseCommit"], ["--expected-revision", "expectedRevision"], ["--prompt", "prompt"],
  ["--credential-reference", "credentialReference"], ["--credential-generation", "credentialGeneration"],
  ["--backend", "backend"], ["--deadline-ms", "deadlineMs"],
];

const backendOf = (opts) => (opts.backendSpecified && opts.backend ? ` --backend ${opts.backend}` : "");
export const oneSchedule = (sub, opts) => `dure schedule ${sub} needs one schedule ID; dure schedule list${backendOf(opts)} shows them.`;
const wholeRevision = (revision) => Number.isSafeInteger(revision) && revision >= 1;
const revisionNeeded = (scheduleId, opts) =>
  `--expected-revision N is needed, a whole number from 1: dure schedule show ${scheduleId}${backendOf(opts)} prints the revision.`;

/** An option whose value is one of the command's own options: it was given
 * none, and took the next word. `options` is every option the command takes. */
function swallowed(opts, options) {
  const taken = VALUES.find(([, key]) => typeof opts[key] === "string" && options.includes(opts[key]));
  return taken ? `${taken[0]} needs a value: ${opts[taken[1]]} came right after it.` : null;
}

/** The first thing wrong with a `dure schedule` command other than `set` and
 * `prune`, or null. `action` is the command as the backend names it, `sub`
 * as it was typed, `prompt` what the command read as the prompt, and
 * `options` every option it takes. */
export function scheduleUsageProblem(opts, { action, sub, scheduleId, expectedRevision, prompt, positionalPrompt, sendsToAgent, options = [] }) {
  const creating = action === "put";
  const newAgent = NEW_AGENT_OPTIONS.filter(([given]) => given(opts)).map(([, flag]) => flag);
  const credentials = [[opts.credentialReference, "--credential-reference"], [opts.credentialGeneration, "--credential-generation"]]
    .filter(([given]) => Boolean(given)).map(([, flag]) => flag);
  const refusal = creating && opts.skipPermissions && permissionRefusal(opts.provider || "claude", "bypass_approvals");
  const noValue = creating ? swallowed(opts, options) : null;
  return first([
    [noValue !== null, () => noValue],
    [creating && Boolean(opts.prompt) && Boolean(positionalPrompt), () => "Give the prompt once: with --prompt or as text."],
    [sendsToAgent && !opts.agent, () => "--agent needs an agent's name or ID; dure ls shows them."],
    [sendsToAgent && newAgent.length > 0, () => `--agent sends the prompt to an agent that exists, so it takes no ${oneOf(newAgent)}: ` +
      `${newAgent.length > 1 ? "those describe" : "that describes"} a new one.`],
    [creating && opts.worktree === false && Boolean(opts.baseCommit), () => "--no-worktree runs in the project's folder, so it takes no --base-commit."],
    [creating && opts.projectSpecified && opts.pathSpecified, () => "--project and --path both select the project: give one."],
    [creating && opts.projectSpecified && !opts.project, () => `--project needs a project's name or ID; dure projects list${backendOf(opts)} shows them.`],
    [creating && opts.pathSpecified && !opts.path, () => "--path needs a directory."],
    [creating && credentials.length === 1, () => "--credential-reference and --credential-generation go together: give both or neither."],
    [refusal, () => refusal.message],
    [creating && !opts.cron, () => '--cron "M H D M W" is needed: it says when the schedule runs.'],
    [creating && !prompt, () => "Give the prompt: as text, or with --prompt."],
    [action === "list" && opts.rest.length !== 1, () => "dure schedule list takes only options."],
    [["show", "delete", "run_once"].includes(action) && (opts.rest.length !== 2 || !scheduleId), () => oneSchedule(sub, opts)],
    [["delete", "run_once"].includes(action) && !wholeRevision(expectedRevision), () => revisionNeeded(scheduleId, opts)],
    [action === "occurrences" && opts.rest.length > 2, () => "dure schedule runs takes one schedule ID at most."],
    [action === "inspect" && opts.rest.length !== 2, () => `dure schedule inspect needs one run key; dure schedule runs${backendOf(opts)} shows them.`],
    [!creating && credentials.length === 1, () => `dure schedule ${sub} takes no ${credentials[0]}.`],
  ]);
}

/** The first thing wrong with a `dure schedule set`, or null. `changes` is
 * what the command read as the fields to change, and `options` every option
 * it takes. An option that only a new schedule takes never comes this far:
 * see `fixedByCreate`. */
export function scheduleSetProblem(opts, { scheduleId, expectedRevision, changes, options = [] }) {
  const noValue = swallowed(opts, options);
  return first([
    [noValue !== null, () => noValue],
    [opts.rest.length > 2, () => "dure schedule set takes one schedule ID; give a new prompt with --prompt TEXT."],
    [opts.rest.length !== 2 || !scheduleId, () => oneSchedule("set", opts)],
    [!wholeRevision(expectedRevision), () => revisionNeeded(scheduleId, opts)],
    [Boolean(opts.enabled) && Boolean(opts.disabled), () => "--enabled and --disabled say opposite things: give one."],
    [Object.keys(changes).length === 0, () => "Say what to change: --enabled, --disabled, --cron, --timezone, --name, --prompt, --model or --effort."],
  ]);
}

/** What `set` says about an option that `create` takes and it doesn't. */
export const fixedByCreate = (flag) =>
  `set doesn't change ${flag}: a schedule keeps its ID, and the agent it starts or sends to. Create another schedule for that.`;
