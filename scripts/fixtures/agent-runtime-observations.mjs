/** Backend answers to `agent_runtime.projection.inspect`, in the shapes
 * cli/lib/contracts/agent-runtime.mjs accepts. */

/** An Agent whose runtime selection is stable on `authority`: a Chat one
 * (`chatAuthority(binding)`) or one that runs in its terminal. */
export function stableRuntimeObservation({ agentId, authority, providerId = "claude" }) {
  return {
    schemaVersion: 1, state: "stable",
    receipt: { schemaVersion: 1, agentId, selectionRevision: 1, providerId, authority },
    projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId, workspaceId: "workspace-1", providerId },
      workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo" },
      project: { projectId: "project-1", rootPath: "/repo" } },
  };
}

export const chatAuthority = (binding) => ({ interactionProfile: "structured_protocol", binding });

/** An Agent moved to its terminal; it keeps its earlier conversation. */
export const terminalAuthority = { interactionProfile: "native_cli", authority: { sessionId: "session-9" } };

export const unmanagedRuntimeObservation = (agentId) => ({ schemaVersion: 1, state: "unmanaged", agentId });
