import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { exactKeysWithOptional } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";

export function startSupport(profile, worktree, providerId) {
  const required = worktree.kind === "cloud"
    ? ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
    : ["agent_spawn.start.v1"];
  if (worktree.kind === "cloud" && providerId === "claude") required.push("agent_spawn.cloud_claude.v1");
  if (required.every((capability) => profile.expected?.capabilities?.includes(capability))) return { required };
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

export function startRequest(request, { prompt, implicitProject, agentNameSupplied, prepareOnly }) {
  const { projectId, projectPath, agentName, agentNameSupplied: _supplied,
    promptDigest: _digest, includePresentationProject: _presentation, ...settings } = request;
  return { ...settings, note: prompt, prepareOnly,
    place: projectId !== undefined ? { kind: "project", projectId }
      : projectPath !== undefined ? { kind: implicitProject ? "current_directory" : "registered_path", path: projectPath }
        : { kind: "no_project" },
    ...(agentNameSupplied ? { name: agentName } : {}),
  };
}

/** New adds place and first-note identity around the existing Run receipt.
 * The caller's receipt parser remains the one owner of its validation. */
export function startPayload(value, expected, nameSupplied, readReceipt) {
  if (!exactKeysWithOptional(value, ["schemaVersion", "receipt", "place", "conversation"], ["presentationProject"]) ||
      value.schemaVersion !== 1 || !validProjectPath(value.place?.path) ||
      !["project", "no_project"].includes(value.place.kind) ||
      (value.conversation !== null && (!isDureDomainIdV1(value.conversation?.conversation) ||
        !Number.isSafeInteger(value.conversation?.seq) || value.conversation.seq < 1))) {
    return { error: "backend_agent_spawn_payload_invalid" };
  }
  const actual = value.receipt?.plan?.request;
  if (!actual) return { error: "backend_agent_spawn_payload_invalid" };
  const wanted = { ...expected, agentNameSupplied: true,
    ...(!nameSupplied ? { agentName: actual.agentName } : {}),
    includePresentationProject: value.presentationProject !== undefined,
  };
  if (wanted.projectId === undefined) wanted.projectId = actual.projectId;
  delete wanted.projectPath;
  const parsed = readReceipt({ schemaVersion: value.schemaVersion, receipt: value.receipt,
    ...(value.presentationProject ? { presentationProject: value.presentationProject } : {}),
  }, "preview", wanted);
  return { ...parsed, place: value.place, conversation: value.conversation };
}
