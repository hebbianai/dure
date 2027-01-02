import { approvalCapability, approvalRefusal } from "./permission-override.mjs";
import { PROVIDER_CHOICE, validProviderNotice } from "./contracts/launch-provider.mjs";
import { readLevelSelection, validLevelRequest, WORK_LEVEL } from "./contracts/work-level-launch.mjs";
import { validAutomaticSelection } from "./contracts/provider-launch-selection.mjs";
import { KNOWN_CONTROL_PLANE_CAPABILITIES } from "./control-plane-contract.mjs";
import { validEnvironmentName } from "./contracts/cloud-environments.mjs";
import { validCloudEnvironment } from "./contracts/agent-spawn-worktree.mjs";
import { isDureDomainIdV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { exactKeysWithOptional } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";
import {
  UNPICKED_ACCOUNT_CHOICES, accountChoiceCapability, allowsLaunchAccountChange, validAccountNotice,
} from "./contracts/launch-account.mjs";

const REMOTE_WRITER = "agent_spawn.cloud_antigravity.v1";
// Whether this build ships the writer at all: the start may go to a backend
// on another platform.
const supportsRemote = KNOWN_CONTROL_PLANE_CAPABILITIES.includes(REMOTE_WRITER);

// The choice travels as words in the task: the agent reads it there, everyone
// sees it, and it needs nothing new of the backend.
const PUSH_WORDS = {
  "--push": "Push your changes when you are done.",
  "--no-push": "Don't publish your changes: don't push them.",
};

export function cloudTask(task, push) {
  return push ? `${task}\n\n${PUSH_WORDS[[...push][0]]}` : task;
}

export function cloudRunProblem(providerId, opts) {
  if (opts.here && (opts.cloud || opts.cloudIfPossible)) return "Pass --here or a cloud option, not both.";
  if (opts.now && opts.whenRoom) return "Pass --now or --when-room, not both.";
  if (opts.whenRoom && (opts.cloud || opts.cloudIfPossible)) {
    return "Pass --when-room for work on a computer, not with --cloud or --cloud-if-possible.";
  }
  if (opts.whenRoom && opts.handOff) {
    return "Pass --hand-off without --when-room; hand-off starts immediately.";
  }
  if (providerId === "auto" && opts.account !== undefined) return "Choose a service to use a specific account.";
  if (opts.cloudIfPossible) {
    if (opts.cloud) return "Pass --cloud or --cloud-if-possible, not both.";
    if (opts.listEnvironments || opts.environmentId !== undefined || opts.push) {
      return "--env, --push, --no-push and --list-environments require --cloud.";
    }
  }
  if (!opts.cloud) {
    if (opts.listEnvironments) return "--list-environments requires --cloud.";
    if (opts.environmentId !== undefined) return "--env requires --cloud.";
    if (opts.push) return "--push and --no-push require --cloud.";
    return;
  }
  if (opts.push?.size > 1) return "Pass --push or --no-push, not both.";
  if (opts.push && providerId === "antigravity") return "--push and --no-push are for Codex and Claude.";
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

export const AGENT_ORIGIN = "agent_spawn.started_by_agent.v1";
export const acceptsAgentOrigin = (profile) => profile?.expected?.capabilities?.includes(AGENT_ORIGIN) === true;

/** Fence both preview and launch against a different backend answering
 * than the one which advertised the approval switches. */
export function launchSupport(profile, starts, request, choice, unattended, startedByAgent, handOff) {
  const { providerId, worktree, executionProfile } = request;
  // Hand-off restores provider rules without the caller typing an override.
  const permissionOverride = handOff ? undefined : request.permissionOverride;
  const refusal = approvalRefusal(profile, providerId, permissionOverride);
  if (refusal) return { unsupported: { code: refusal.code, details: {
    message: refusal.message, disposition: "terminal", profileId: profile.id,
  } } };
  if (request.workLevel !== undefined && (!starts || providerId !== "auto" || request.model !== undefined ||
      executionProfile !== undefined || choice || worktree?.kind === "cloud" || !validLevelRequest(request.workLevel))) {
    return { unsupported: { code: "agent_spawn_request_invalid", details: {
      message: "Choose a valid kind of work for a new start on this computer or a server.", disposition: "terminal",
    } } };
  }
  const support = starts ? startSupport(profile, worktree, providerId, choice, executionProfile, unattended, startedByAgent, request.workLevel)
    : { required: ["agent_spawn.preview.v2"] };
  const capability = approvalCapability(providerId, permissionOverride);
  if (capability) support.required?.push(capability);
  return support;
}

export function startSupport(profile, worktree, providerId, choice, executionProfile, unattended, startedByAgent, workLevel) {
  const cloud = worktree?.kind === "cloud";
  const required = cloud
    ? ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
    : ["agent_spawn.start.v1"];
  if (cloud && providerId === "claude") required.push("agent_spawn.cloud_claude.v1");
  const remote = cloud && providerId === "antigravity";
  if (remote) required.push(REMOTE_WRITER);
  if (providerId === "auto") required.push(PROVIDER_CHOICE);
  if (workLevel) required.push(WORK_LEVEL);
  if (unattended) required.push(AGENT_SPAWN_UNATTENDED_CAPABILITY);
  if (startedByAgent === true && acceptsAgentOrigin(profile)) required.push(AGENT_ORIGIN);
  if ((!remote || supportsRemote) && required.every((capability) => profile.expected?.capabilities?.includes(capability))) {
    for (const wanted of choice === "app_selected" ? UNPICKED_ACCOUNT_CHOICES : choice ? [choice] : []) {
      const capability = accountChoiceCapability(executionProfile, worktree, wanted);
      if (profile.expected.capabilities.includes(capability)) {
        return { required: [...required, capability], accountChoice: wanted };
      }
    }
    return { required };
  }
  return { unsupported: {
    code: "agent_spawn_start_unsupported",
    details: {
      message: cloud
        ? "Update the backend to start a Cloud agent."
        : workLevel ? "Update the selected backend to start by kind of work."
          : "Update the backend to start a new agent from this note.",
      disposition: "terminal", profileId: profile.id,
    },
  } };
}

/** The backend takes the caller's word that nobody is at a start to answer its
 * provider, for a start whose Run doesn't say so itself. */
export const AGENT_SPAWN_UNATTENDED_CAPABILITY = "agent_spawn.unattended.v1";

export function startPlace({ projectId, projectPath, implicitProject }) {
  return projectId !== undefined ? { kind: "project", projectId }
    : projectPath !== undefined ? { kind: implicitProject ? "current_directory" : "registered_path", path: projectPath }
      : { kind: "no_project" };
}

/** The handle a New request is checked with. New makes the real one from a
 * name in plain words, or from the task when there is no name. */
export const startHandle = (name) => isDureSlugV1(name) ? name : "agent";

export function startRequest(request, { prompt, implicitProject, name, prepareOnly, accountChoice, unattended, baseCommitSha, required = [] }) {
  const { projectId, projectPath, agentName: _handle, agentNameSupplied: _supplied,
    promptDigest: _digest, includePresentationProject: _presentation,
    includeStartFolder: _startFolder, ...settings } = request;
  return { ...settings, note: prompt, prepareOnly,
    ...(accountChoice ? { accountChoice } : {}),
    ...(unattended ? { unattended } : {}),
    // Only for a worktree that the backend makes. One that names a commit takes it.
    ...(baseCommitSha && settings.worktree === undefined ? { baseCommitSha } : {}),
    ...(required.includes(AGENT_ORIGIN) ? { startedByAgent: true } : {}),
    place: startPlace({ projectId, projectPath, implicitProject }),
    ...(name === undefined ? {} : { name }),
  };
}

/** New adds place and first-note identity around the existing Run receipt.
 * The caller's receipt parser remains the one owner of its validation. */
export function startPayload(value, expected, handleSupplied, readReceipt, accountChoice) {
  const notice = value?.accountNotice;
  const automatic = expected.providerId === "auto";
  const optional = ["presentationProject"];
  if (automatic) {
    if (expected.executionProfile !== undefined || accountChoice ||
        (expected.workLevel === undefined && !validProviderNotice(value?.providerNotice))) {
      return { error: "backend_agent_spawn_payload_invalid" };
    }
    optional.push("providerNotice");
  }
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
  if (automatic) {
    if (wanted.workLevel !== undefined) {
      const choice = readLevelSelection(wanted, actual, value.providerNotice, { preparation: true });
      if (!choice || wanted.model !== undefined) return { error: "backend_agent_spawn_payload_invalid" };
      delete wanted.workLevel;
      wanted.effort = choice.effort;
    } else if (!validAutomaticSelection(actual.providerId, actual.executionProfile, actual.model, wanted.model) || !actual.executionProfile) {
      return { error: "backend_agent_spawn_payload_invalid" };
    }
    wanted.providerId = actual.providerId;
    wanted.executionProfile = actual.executionProfile;
    wanted.permissionOverride ??= "require_approvals";
    if (actual.model !== undefined) wanted.model = actual.model;
  }
  if (allowsLaunchAccountChange(accountChoice, notice, expected.worktree,
      expected.executionProfile, actual.executionProfile)) {
    wanted.executionProfile = actual.executionProfile;
  }
  if (wanted.projectId === undefined) wanted.projectId = actual.projectId;
  delete wanted.projectPath;
  const parsed = readReceipt({ schemaVersion: value.schemaVersion, receipt: value.receipt,
    ...(value.presentationProject ? { presentationProject: value.presentationProject } : {}),
  }, "preview", wanted);
  return { ...parsed, place: value.place, conversation: value.conversation, accountNotice: notice, providerNotice: value.providerNotice };
}
