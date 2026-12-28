// What is wrong with the options of a start, said in one line. `dure run`
// answered every such mistake with its whole help, which names none of them.
import { isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { isProviderEffortSelection, isProviderModelSelection } from "./contracts/provider-launch-selection.mjs";

const PERMISSION_OVERRIDES = Object.freeze(["require_approvals", "auto_edit", "bypass_approvals"]);
const RUNTIMES = ["chat", "terminal"];
/** Where every option is, said after the one that is wrong. */
export const RUN_OPTIONS_HINT = "Every option: dure run --help";
const NAME_RULE = "1 to 64 lowercase letters, digits, dots, underscores or hyphens, beginning and ending with a letter or digit";

const oneOf = (values) => (values.length > 1 ? `${values.slice(0, -1).join(", ")} or ${values.at(-1)}` : values[0]);
/** The problem of the first check that is wrong and has one to name. */
const first = (checks) => checks.find(([wrong, problem]) => wrong && problem)?.[1] ?? null;

/** What is wrong with the parent flags `dure run` and `dure spawn preview`
 * share (--parent AGENT, --parent SESSION_ID --parent-workspace ID, or
 * --no-parent), or null. */
export function runParentProblem(opts) {
  return first([
    [opts.parent !== undefined && !opts.parent, "--parent needs an agent's name, Agent ID or Session ID."],
    [opts.parentWorkspace !== undefined && (!opts.parentWorkspace || opts.parent === undefined),
      "--parent-workspace needs a workspace ID, and --parent SESSION_ID beside it."],
    [opts.noParent === true && opts.parent !== undefined, "--no-parent and --parent say opposite things: give one."],
  ]);
}

/** What is wrong with a given --model or --effort, or null: neither is a
 * value a provider can be passed. */
function launchSelectionProblem(opts) {
  return first([
    [opts.model !== undefined && !isProviderModelSelection(opts.model),
      "--model takes a model's name: letters, digits and . _ [ ] / : - without spaces, at most 256 characters."],
    [opts.effort !== undefined && !isProviderEffortSelection(opts.effort),
      "--effort takes one word: letters, digits and . _ - without spaces, at most 64 characters."],
  ]);
}

/** What is wrong with the approvals a start asks for, or null. */
function permissionProblem(opts) {
  return first([
    [opts.skipPermissions === true && opts.permissionOverride !== undefined,
      "--skip-permissions and --permission-override both choose the approvals: give one."],
    [opts.permissionOverride !== undefined && !PERMISSION_OVERRIDES.includes(opts.permissionOverride),
      `--permission-override is ${oneOf(PERMISSION_OVERRIDES)}.`],
  ]);
}

/** The first thing wrong with the options of a `dure run` (or a bare `dure
 * spawn`, `legacySpawn`), or null. `prompt` is the task as the command read
 * it; the lists are the values the options take. */
export function runUsageProblem(opts, { prompt, positionalPrompt, legacySpawn = false, mergePolicies, sendDeliveries, notifyModes }) {
  const task = "as text, with --prompt-file PATH, or with - on standard input";
  return first([
    [opts.account !== undefined && !opts.account, "--account needs an account ID, or default."],
    [opts.listEnvironments && Boolean(prompt || opts.environmentId !== undefined || opts.lead),
      "--list-environments only lists them: leave out the task, --env and --lead."],
    [opts.mergePolicy !== undefined && opts.lead !== true, "--merge-policy needs --lead."],
    [opts.mergePolicy !== undefined && !mergePolicies.includes(opts.mergePolicy), `--merge-policy is ${oneOf(mergePolicies)}.`],
    [legacySpawn && Boolean(opts.prompt) && Boolean(positionalPrompt), "Give the task once: with --prompt or as text."],
    [legacySpawn && Boolean(opts.agent) && Boolean(opts.provider) && opts.agent !== opts.provider,
      "--agent and --provider name different providers: give one."],
    [opts.projectSpecified && !opts.project, "--project needs a project's name or ID; dure projects list shows them."],
    [opts.pathSpecified && !opts.path, "--path needs a directory."],
    [opts.projectSpecified && opts.pathSpecified, "--project and --path both select the project: give one."],
    [opts.spaceSpecified && !opts.space, "--space needs a Space's ID or name; dure spaces list shows them."],
    [opts.worktreeSpecified && opts.worktree !== false && !opts.worktree, "--worktree needs a name."],
    [typeof opts.worktree === "string" && !isDureSlugV1(opts.worktree), `--worktree takes a name of ${NAME_RULE}.`],
    [(opts.baseCommit !== undefined || opts.branch !== undefined) && typeof opts.worktree !== "string",
      "--base-commit and --branch belong to --worktree NAME."],
    [opts.setupCommand !== undefined && (!opts.setupCommand || typeof opts.worktree !== "string"),
      "--setup-command needs a command, and --worktree NAME to run it in."],
    [opts.runtime !== undefined && !RUNTIMES.includes(opts.runtime), `--runtime is ${oneOf(RUNTIMES)}.`],
    [opts.runtime === "chat" && opts.setupCommand !== undefined, "--setup-command needs a terminal session: leave out --runtime chat."],
    [opts.sendDelivery !== undefined && !sendDeliveries.includes(opts.sendDelivery), `--send-delivery is ${oneOf(sendDeliveries)}.`],
    [opts.sendDelivery !== undefined && opts.runtime === "chat", "--send-delivery inbox needs a terminal session: leave out --runtime chat."],
    [opts.baseCommit !== undefined && !opts.baseCommit, "--base-commit needs a commit."],
    [opts.branch !== undefined && !opts.branch, "--branch needs a name."],
    [opts.windowLabel !== undefined, "--window-label belongs to dure spawn --reuse."],
    [true, runParentProblem(opts)],
    [true, launchSelectionProblem(opts)],
    [opts.notify !== undefined && !notifyModes.includes(opts.notify), `--notify is ${oneOf(notifyModes)}.`],
    [true, permissionProblem(opts)],
    // Last, so that an option that is wrong is named before a task that is missing.
    [!opts.listEnvironments && !legacySpawn && !prompt,
      opts.lead === true ? `--lead needs the goal: ${task}.` : `Give the task: ${task}.`],
  ]);
}

/** The first thing wrong with a `dure spawn --reuse`, or null. It continues
 * an agent that exists, so it takes no option that starts a new one. */
export function spawnReuseProblem(opts, { positionalPrompt }) {
  const starting = [
    [opts.pathSpecified === true, "--path"], [opts.worktreeSpecified === true, "--worktree"], [opts.spaceSpecified === true, "--space"],
    [opts.baseCommit !== undefined, "--base-commit"], [opts.branch !== undefined, "--branch"],
    [opts.skipPermissions === true, "--skip-permissions"], [opts.permissionOverride !== undefined, "--permission-override"],
    [opts.setupCommand !== undefined, "--setup-command"], [opts.runtime !== undefined, "--runtime"],
    [opts.sendDelivery !== undefined, "--send-delivery"], [opts.backendSpecified === true, "--backend"],
    [opts.account !== undefined, "--account"], [opts.noRecovery === true, "--no-recovery"], [opts.ephemeral === true, "--ephemeral"],
    [opts.model !== undefined, "--model"], [opts.effort !== undefined, "--effort"],
    [opts.parent !== undefined, "--parent"], [opts.parentWorkspace !== undefined, "--parent-workspace"], [opts.noParent === true, "--no-parent"],
  ].filter(([given]) => given).map(([, flag]) => flag);
  return first([
    [!opts.project || !opts.name, "dure spawn --reuse needs --project PROJECT and --name AGENT."],
    [Boolean(opts.prompt) && Boolean(positionalPrompt), "Give the prompt once: with --prompt or as text."],
    [Boolean(opts.agent) && Boolean(opts.provider) && opts.agent !== opts.provider, "--agent and --provider name different providers: give one."],
    [starting.length > 0, `dure spawn --reuse continues an agent that exists, so it takes no ${oneOf(starting)}.`],
  ]);
}
