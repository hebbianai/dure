import { AGENT_SPAWN_SEND_DELIVERIES } from "./agent-spawn-query.mjs";
import { invalidRunParentOptions } from "./cli-options.mjs";
import { isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { isPermissionOverride } from "./permission-override.mjs";
import { CHILD_RESULT_NOTIFY_MODES } from "./run-child-results.mjs";
import { invalidLaunchSelection } from "./run-launch-selection.mjs";

/** Check the complete command before reserving work or resolving a destination. */
export function invalidRunOptions(opts, { legacySpawn, prompt, positionalPrompt, leadRun }) {
  return (
    (opts.account !== undefined && !opts.account) ||
    (opts.listEnvironments ? Boolean(prompt || opts.environmentId !== undefined || opts.lead) : !legacySpawn && !prompt) ||
    (opts.mergePolicy !== undefined &&
      (opts.lead !== true ||
        !leadRun.LEAD_MERGE_POLICIES.includes(opts.mergePolicy))) ||
    (legacySpawn && Boolean(opts.prompt) && Boolean(positionalPrompt)) ||
    (legacySpawn &&
      Boolean(opts.agent) &&
      Boolean(opts.provider) &&
      opts.agent !== opts.provider) ||
    (opts.projectSpecified && !opts.project) ||
    (opts.pathSpecified && !opts.path) ||
    (opts.projectSpecified && opts.pathSpecified) ||
    (opts.spaceSpecified && !opts.space) ||
    (opts.worktreeSpecified && opts.worktree !== false && !opts.worktree) ||
    (typeof opts.worktree === "string" && !isDureSlugV1(opts.worktree)) ||
    ((opts.baseCommit !== undefined || opts.branch !== undefined) &&
      typeof opts.worktree !== "string") ||
    (opts.setupCommand !== undefined &&
      (!opts.setupCommand || typeof opts.worktree !== "string")) ||
    (opts.runtime !== undefined && !["chat", "terminal"].includes(opts.runtime)) ||
    (opts.runtime === "chat" && opts.setupCommand !== undefined) ||
    (opts.sendDelivery !== undefined &&
      (!AGENT_SPAWN_SEND_DELIVERIES.includes(opts.sendDelivery) || opts.runtime === "chat")) ||
    (opts.baseCommit !== undefined && !opts.baseCommit) ||
    (opts.branch !== undefined && !opts.branch) ||
    opts.windowLabel !== undefined ||
    invalidRunParentOptions(opts) || invalidLaunchSelection(opts) ||
    (opts.notify !== undefined && !CHILD_RESULT_NOTIFY_MODES.includes(opts.notify)) ||
    (opts.skipPermissions === true && opts.permissionOverride !== undefined) ||
    (opts.permissionOverride !== undefined &&
      !isPermissionOverride(opts.permissionOverride))
  );
}
