import { KNOWN_CONTROL_PLANE_CAPABILITIES } from "./control-plane-contract.mjs";
import { validEnvironmentName } from "./contracts/cloud-environments.mjs";
import { validCloudEnvironment } from "./contracts/agent-spawn-worktree.mjs";
import { isDureDomainIdV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { exactKeysWithOptional } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";

const ACCOUNT_CHOICE = "agent_spawn.account_choice.v1";
const REMOTE_WRITER = "agent_spawn.cloud_antigravity.v1";
// Whether this build ships the writer at all: the start may go to a backend
// on another platform.
const supportsRemote = KNOWN_CONTROL_PLANE_CAPABILITIES.includes(REMOTE_WRITER);

export function cloudRunProblem(providerId, opts) {
  if (providerId === "antigravity") {
    if (!validCloudEnvironment(providerId, opts.environmentId)) return "Pass the exact remote project ID to --env.";
    if (!opts.account) return "Choose the remote project’s login with --account.";
    if (!supportsRemote) return "This build cannot start a remote terminal cloud agent.";
  } else if (providerId === "claude") {
    if (opts.environmentId !== undefined) return "--env selects a Codex Cloud environment. Omit it for Claude.";
  } else if (providerId === "codex") {
    if (opts.environmentId !== undefined && !validEnvironmentName(opts.environmentId)) {
      return "Pass an environment name or the complete published environment ID to --env.";
    }
  } else {
    return "--cloud supports Codex and Claude. Use --provider codex or --provider claude.";
  }
  if (opts.worktreeSpecified || opts.setupCommand !== undefined || opts.runtime === "terminal" ||
      opts.sendDelivery !== undefined || opts.permissionOverride !== undefined || opts.skipPermissions ||
      opts.model !== undefined || opts.effort !== undefined) {
    return "Cloud agents use chat. Remove worktree, setup, permission, model, effort, terminal and inbox options.";
  }
}

export function startSupport(profile, worktree, providerId, choice) {
  const required = worktree.kind === "cloud"
    ? ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
    : ["agent_spawn.start.v1"];
  if (worktree.kind === "cloud" && providerId === "claude") required.push("agent_spawn.cloud_claude.v1");
  const remote = worktree.kind === "cloud" && providerId === "antigravity";
  if (remote) required.push(REMOTE_WRITER);
  if ((!remote || supportsRemote) && required.every((capability) => profile.expected?.capabilities?.includes(capability))) {
    if (choice && worktree.kind !== "cloud" && profile.expected.capabilities.includes(ACCOUNT_CHOICE)) {
      return { required: [...required, ACCOUNT_CHOICE], accountChoice: choice };
    }
    return { required };
  }
  return { unsupported: {
    code: "agent_spawn_start_unsupported",
    details: {
      message: worktree.kind === "cloud"
        ? "Update the backend to start a Cloud agent."
        : "Update the backend to start a new agent from this note.",
      disposition: "terminal", profileId: profile.id,
    },
  } };
}

export function startPlace({ projectId, projectPath, implicitProject }) {
  return projectId !== undefined ? { kind: "project", projectId }
    : projectPath !== undefined ? { kind: implicitProject ? "current_directory" : "registered_path", path: projectPath }
      : { kind: "no_project" };
}

/** The handle a New request is checked with. New makes the real one from a
 * name in plain words, or from the task when there is no name. */
export const startHandle = (name) => isDureSlugV1(name) ? name : "agent";

export function startRequest(request, { prompt, implicitProject, name, prepareOnly, accountChoice }) {
  const { projectId, projectPath, agentName: _handle, agentNameSupplied: _supplied,
    promptDigest: _digest, includePresentationProject: _presentation, ...settings } = request;
  return { ...settings, note: prompt, prepareOnly,
    ...(accountChoice ? { accountChoice } : {}),
    place: startPlace({ projectId, projectPath, implicitProject }),
    ...(name === undefined ? {} : { name }),
  };
}

function validAccountNotice(notice, choice) {
  if (!choice || !exactKeysWithOptional(notice, ["reason"], ["limit", "alternative"])) return false;
  const { reason, alternative, limit } = notice;
  if (reason === "planned") return choice === "app_selected" && Object.keys(notice).length === 1;
  return reason === "limit" && exactKeysWithOptional(limit, ["window", "resetsAtMs"], ["scope"]) &&
    ["5h", "weekly", "usage"].includes(limit.window) && Number.isSafeInteger(limit.resetsAtMs) &&
    limit.resetsAtMs > 0 && Number.isFinite(new Date(limit.resetsAtMs).getTime()) &&
    (limit.scope === undefined || (typeof limit.scope === "string" && /^[\p{L}\p{N}][\p{L}\p{N} ._-]{0,63}$/u.test(limit.scope))) &&
    (alternative === undefined || (choice === "fixed" && isDureDomainIdV1(alternative)));
}

/** New adds place and first-note identity around the existing Run receipt.
 * The caller's receipt parser remains the one owner of its validation. */
export function startPayload(value, expected, handleSupplied, readReceipt, accountChoice) {
  const notice = value?.accountNotice;
  const optional = ["presentationProject"];
  if (validAccountNotice(notice, accountChoice)) optional.push("accountNotice");
  if (!exactKeysWithOptional(value, ["schemaVersion", "receipt", "place", "conversation"], optional) ||
      value.schemaVersion !== 1 || !validProjectPath(value.place?.path) ||
      !["project", "no_project"].includes(value.place.kind) ||
      (value.conversation !== null && (!isDureDomainIdV1(value.conversation?.conversation) ||
        !Number.isSafeInteger(value.conversation?.seq) || value.conversation.seq < 1))) {
    return { error: "backend_agent_spawn_payload_invalid" };
  }
  const actual = value.receipt?.plan?.request;
  if (!actual) return { error: "backend_agent_spawn_payload_invalid" };
  const wanted = { ...expected, agentNameSupplied: true,
    ...(!handleSupplied ? { agentName: actual.agentName } : {}),
    includePresentationProject: value.presentationProject !== undefined,
  };
  // Only a requested choice with a reason may change the credential.
  // The receipt parser still validates the full, generation-pinned profile.
  if (notice && accountChoice === "app_selected" && actual.executionProfile?.kind === "credential_reference"
      && actual.executionProfile.reference_id !== expected.executionProfile.reference_id) {
    wanted.executionProfile = actual.executionProfile;
  }
  if (wanted.projectId === undefined) wanted.projectId = actual.projectId;
  delete wanted.projectPath;
  const parsed = readReceipt({ schemaVersion: value.schemaVersion, receipt: value.receipt,
    ...(value.presentationProject ? { presentationProject: value.presentationProject } : {}),
  }, "preview", wanted);
  return { ...parsed, place: value.place, conversation: value.conversation, accountNotice: notice };
}
