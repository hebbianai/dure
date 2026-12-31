// What is wrong with the options of a start, said in one line that names the
// option and what it takes.
import { workLevels } from "./contracts/work-levels.mjs";
import { shutdownRefusal } from "./contracts/provider-catalog.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { isPermissionOverride, PERMISSION_OVERRIDE_MODES } from "./contracts/permission-resolution.mjs";
import { permissionRefusal } from "./permission-override.mjs";
import { launchSelectionProblem } from "./run-launch-selection.mjs";

const RUNTIMES = ["chat", "terminal"];
/** Where the options are, said after the one that is wrong. */
export const RUN_OPTIONS_HINT = "The options: dure run --help";

const oneOf = (values) => (values.length > 1 ? `${values.slice(0, -1).join(", ")} or ${values.at(-1)}` : values[0]);
export const RUN_KIND_HINT = `--kind takes ${oneOf(workLevels)}.`;
/** The problem of the first check that is wrong and has one to name. */
const first = (checks) => checks.find(([wrong, problem]) => wrong && problem)?.[1] ?? null;

export function requestedRunProvider(opts, legacySpawn) {
  const requestedProviderId = opts.provider || (legacySpawn && opts.agent) || undefined;
  const refusal = shutdownRefusal(requestedProviderId);
  if (legacySpawn || opts.kind === undefined || refusal) return { requestedProviderId, refusal };
  const invalid = (message) => ({ refusal: { code: "agent_spawn_request_invalid", message } });
  if (!workLevels.includes(opts.kind)) return invalid(RUN_KIND_HINT);
  if (opts.model !== undefined) return { requestedProviderId };
  if (opts.cloud) return invalid("A kind of work needs a computer or server. Omit --cloud or choose a model.");
  const providerId = requestedProviderId === "auto" ? undefined : requestedProviderId;
  if (opts.account !== undefined && !providerId) {
    return invalid("Account IDs belong to a provider. Use --kind " + opts.kind + " --provider NAME --account ID|default.");
  }
  return { requestedProviderId: "auto", level: { kind: opts.kind, ...(providerId ? { providerId } : {}) } };
}

/** What is wrong with the parent flags `dure run` and `dure spawn preview`
 * share (--parent AGENT, --parent SESSION_ID --parent-workspace ID, or
 * --no-parent), or null. */
export function runParentProblem(opts) {
  return first([
    [opts.noParent === true && (opts.parent !== undefined || opts.parentWorkspace !== undefined),
      "--no-parent goes without --parent and --parent-workspace: give one or the other."],
    [opts.parent !== undefined && !opts.parent, "--parent needs an agent's name, Agent ID or Session ID."],
    [opts.parentWorkspace !== undefined && (!opts.parentWorkspace || opts.parent === undefined),
      "--parent-workspace needs a workspace ID, and --parent SESSION_ID beside it."],
  ]);
}

/** Resolve the hand-off only after validating what the caller typed. */
export function runPermissions(opts) {
  if (opts.handOff) return { handOff: true, permissionOverride: "require_approvals" };
  return { permissionOverride: opts.skipPermissions ? "bypass_approvals" : opts.permissionOverride };
}

/** What is wrong with the approvals a start asks for, or null. */
export function permissionProblem(opts, provider = opts.provider, { automatic = false } = {}) {
  const override = opts.skipPermissions ? "bypass_approvals" : opts.permissionOverride;
  return first([
    [opts.skipPermissions === true && opts.permissionOverride !== undefined,
      "--skip-permissions and --permission-override both choose the approvals: give one."],
    [opts.permissionOverride !== undefined && !isPermissionOverride(opts.permissionOverride),
      `--permission-override is ${oneOf(Object.keys(PERMISSION_OVERRIDE_MODES))}.`],
  ]) ?? (automatic ? null : permissionRefusal(provider || "claude", override)?.message ?? null);
}

/** The first thing wrong with the options of a `dure run` (or a bare `dure
 * spawn`, `legacySpawn`), or null. `prompt` is the task as the command read
 * it; the lists are the values the options take. */
export function runUsageProblem(opts, { prompt, positionalPrompt, legacySpawn = false, mergePolicies, sendDeliveries, notifyModes }) {
  const task = "as text, with --prompt-file PATH, or with - on standard input";
  const branching = [[opts.baseCommit, "--base-commit"], [opts.branch, "--branch"]].filter(([given]) => given !== undefined).map(([, flag]) => flag);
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
    [opts.runtime !== undefined && !RUNTIMES.includes(opts.runtime), `--runtime is ${oneOf(RUNTIMES)}.`],
    // What a Chat agent can't have comes before what else is wrong with the same option.
    [opts.runtime === "chat" && opts.setupCommand !== undefined, "--setup-command needs a terminal session: leave out --runtime chat."],
    [opts.notifyBatch !== undefined && (opts.runtime === "chat" || opts.cloud), "--notify-batch needs a terminal with a durable inbox."],
    [opts.runtime === "chat" && opts.sendDelivery !== undefined, "--send-delivery needs a terminal session: leave out --runtime chat."],
    [opts.sendDelivery !== undefined && !sendDeliveries.includes(opts.sendDelivery), `--send-delivery is ${oneOf(sendDeliveries)}.`],
    [opts.worktreeSpecified && opts.worktree !== false && !opts.worktree, "--worktree needs a name."],
    [typeof opts.worktree === "string" && !isDureSlugV1(opts.worktree), `--worktree takes a name of ${DURE_SLUG_RULE}.`],
    [branching.length > 0 && typeof opts.worktree !== "string",
      `${branching.join(" and ")} only ${branching.length > 1 ? "go" : "goes"} with --worktree NAME.`],
    [opts.setupCommand !== undefined && !opts.setupCommand, "--setup-command needs a command."],
    [opts.setupCommand !== undefined && typeof opts.worktree !== "string", "--setup-command runs in a new worktree: add --worktree NAME."],
    [opts.baseCommit !== undefined && !opts.baseCommit, "--base-commit needs a commit."],
    [opts.branch !== undefined && !opts.branch, "--branch needs a name."],
    [opts.windowLabel !== undefined, "--window-label belongs to dure spawn --reuse."],
    [true, runParentProblem(opts)],
    [true, launchSelectionProblem(opts)],
    [opts.notify !== undefined && !notifyModes.includes(opts.notify), `--notify is ${oneOf(notifyModes)}.`],
    // Auto still validates the mode above. Its selected provider must
    // support that exact mode when the target prepares the plan.
    [true, permissionProblem(opts, opts.provider || (legacySpawn && opts.agent) || (opts.cloud ? "codex" : "claude"),
      { automatic: !legacySpawn && (opts.provider === "auto" || (opts.kind !== undefined && opts.model === undefined)) })],
    // Last, so that an option that is wrong is named before a task that is missing.
    [!opts.listEnvironments && !legacySpawn && !prompt,
      opts.lead === true ? `--lead needs the goal: ${task}.` : `Give the task: ${task}.`],
  ]);
}

/** The first thing wrong with a `dure spawn --reuse`, or null. It continues
 * an agent that exists, so it takes none of the options listed here, which
 * start a new one. */
export function spawnReuseProblem(opts, { positionalPrompt }) {
  const starting = [
    [opts.pathSpecified === true, "--path"], [opts.worktreeSpecified === true, opts.worktree === false ? "--no-worktree" : "--worktree"], [opts.spaceSpecified === true, "--space"],
    [opts.baseCommit !== undefined, "--base-commit"], [opts.branch !== undefined, "--branch"],
    [opts.skipPermissions === true, "--skip-permissions"], [opts.permissionOverride !== undefined, "--permission-override"],
    [opts.setupCommand !== undefined, "--setup-command"], [opts.runtime !== undefined, "--runtime"],
    [opts.notifyBatch !== undefined, "--notify-batch"], [opts.sendDelivery !== undefined, "--send-delivery"], [opts.backendSpecified === true, "--backend"],
    [opts.account !== undefined, "--account"], [opts.noRecovery === true, "--no-recovery"], [opts.ephemeral === true, "--ephemeral"], [opts.whenRoom === true, "--when-room"], [opts.now === true, "--now"],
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
