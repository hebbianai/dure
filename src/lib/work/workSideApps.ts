import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { sameDureBackendRouteTarget } from "@/lib/ipc/dureBackendRoute";
import { type AppConnection, localMailProjects, projectKey } from "@/lib/ipc/mailConnections";
import type { AgentRuntimeBindingV1 } from "@/types";

export type AppTerminal = Extract<AgentRuntimeBindingV1, { runtime: "hmux_managed_v1" }>;

// The IDE project ID can differ from the backend's, or stand for an
// unlisted folder. Match the current terminal to the same catalog and
// full grant identity Settings uses, including the proven server key.
export async function terminalApps(agentId: string, binding: AppTerminal, backendProfileId: string,
	connections: readonly AppConnection[]) {
	const remote = binding.source === "ssh";
	const candidates = connections.filter(row => !row.removing && !row.unsaved &&
		row.projects.some(project => Boolean(project.remote) === remote));
	if (!candidates.length) return [];

	const runtime = await inspectAgentRuntimeProjection({ agentId, backendProfileId });
	if (runtime.state !== "stable" || runtime.interactionProfile !== "native_cli" ||
		runtime.sessionId !== binding.sessionId || runtime.workspaceId !== binding.workspaceId ||
		runtime.routeAuthority.profileId !== backendProfileId || runtime.routeAuthority.target.source !== binding.source ||
		(binding.stopFence && !sameHmuxManagedGeneration(binding.stopFence, runtime.stopFence))) return [];

	const projects = await localMailProjects(remote);
	const current = projects.find(({ project }) =>
		project.id === runtime.projectionContext.workspace.projectId &&
		(!project.remote || sameDureBackendRouteTarget(project.remote.target, runtime.routeAuthority.target)));
	if (!current) return [];
	const key = projectKey(current.project);
	return candidates.filter(row => row.projects.some(grant => projectKey(grant) === key));
}
