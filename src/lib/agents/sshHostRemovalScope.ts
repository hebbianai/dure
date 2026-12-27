import {
	type AgentRemovalRegistrationIdentity,
	agentRemovalRegistrationIdentity,
	sameAgentRemovalTarget,
} from "@/lib/agents/agentRemovalRegistration";
import {
	agentHostProfileId,
	agentReferencesHost,
} from "@/lib/agents/agentHostReferences";
import {
	sameProjectOperationalIdentity,
	sameSshHostOperationalIdentity,
} from "@/lib/agents/resourceOperationalIdentity";
import {
	type ProfileHostEvidence,
	profilesOfHost,
} from "@/lib/ipc/dureBackendProfiles";
import type { Agent, Project, SshHostConfig } from "@/types";

export interface SshHostRemovalScopeState {
	readonly sshHosts: readonly SshHostConfig[];
	readonly projects: readonly Project[];
	readonly agents: readonly Agent[];
}

export interface SshHostRemovalScopeSnapshot {
	readonly hostId: string;
	readonly host?: SshHostConfig;
	readonly projects: readonly Project[];
	readonly agents: readonly AgentRemovalRegistrationIdentity[];
	/** The backend profiles that were the Host's (`profilesOfHost`): a Chat
	 * agent without a project here names its server by its profile alone.
	 * Absent while the catalog was not read. */
	readonly backendProfileIds?: readonly string[];
}

function onHostByProfiles(
	agent: Agent,
	hostId: string,
	projects: readonly Project[],
	backendProfileIds: readonly string[],
): boolean {
	return agentReferencesHost(
		agent,
		hostId,
		projects,
		new Map(backendProfileIds.map((id) => [id, hostId])),
	);
}

/** Whether an Agent outside the Host's projects is on the Host, by the backend
 * profiles that were the Host's when `snapshot` was captured. Where they were
 * not read, one that only they place may be on it, and counts as on it: the
 * removal is refused rather than leave it behind. */
export function agentOnRemovedSshHost(
	agent: Agent,
	snapshot: Pick<SshHostRemovalScopeSnapshot, "hostId" | "backendProfileIds">,
	projects: readonly Project[],
): boolean {
	const { hostId, backendProfileIds } = snapshot;
	return (
		onHostByProfiles(agent, hostId, projects, backendProfileIds ?? []) ||
		(backendProfileIds === undefined &&
			agentHostProfileId(agent, projects) !== undefined)
	);
}

/** `profiles` is the whole catalog; it can be left out only while no Agent
 * needs it to be placed (`agentHostProfileId`). The scope matches no state
 * that has such an Agent then. */
export function captureSshHostRemovalScope(
	hostId: string,
	state: SshHostRemovalScopeState,
	profiles?: readonly ProfileHostEvidence[],
): SshHostRemovalScopeSnapshot {
	const backendProfileIds =
		profiles &&
		profilesOfHost(hostId, profiles, state.sshHosts).map(({ id }) => id);
	const projects = state.projects
		.filter((project) => project.sshHostId === hostId)
		.map((project) => ({ ...project }));
	const projectIds = new Set(projects.map((project) => project.id));
	const host = state.sshHosts.find((candidate) => candidate.id === hostId);
	return {
		hostId,
		...(host ? { host: { ...host } } : {}),
		projects,
		agents: state.agents
			.filter(
				(agent) =>
					projectIds.has(agent.projectId) ||
					onHostByProfiles(
						agent,
						hostId,
						state.projects,
						backendProfileIds ?? [],
					),
			)
			.map(agentRemovalRegistrationIdentity),
		...(backendProfileIds && { backendProfileIds }),
	};
}

/** Exact CAS for the immutable Host scope captured before side effects. */
export function matchesSshHostRemovalScope(
	snapshot: SshHostRemovalScopeSnapshot,
	state: SshHostRemovalScopeState,
): boolean {
	const currentHost = state.sshHosts.find(
		(host) => host.id === snapshot.hostId,
	);
	if (!sameSshHostOperationalIdentity(currentHost, snapshot.host)) return false;

	const projectIds = new Set(snapshot.projects.map((project) => project.id));
	const currentProjects = state.projects.filter(
		(project) =>
			project.sshHostId === snapshot.hostId || projectIds.has(project.id),
	);
	if (
		currentProjects.length !== snapshot.projects.length ||
		currentProjects.some((project) => {
			const expected = snapshot.projects.find(
				(candidate) => candidate.id === project.id,
			);
			return !expected || !sameProjectOperationalIdentity(project, expected);
		})
	) {
		return false;
	}

	const agentIds = new Set(snapshot.agents.map((agent) => agent.id));
	const currentAgents = state.agents.filter(
		(agent) =>
			projectIds.has(agent.projectId) ||
			agentIds.has(agent.id) ||
			agentOnRemovedSshHost(agent, snapshot, state.projects),
	);
	return (
		currentAgents.length === snapshot.agents.length &&
		currentAgents.every((agent) => {
			const expected = snapshot.agents.find(
				(candidate) => candidate.id === agent.id,
			);
			return expected !== undefined && sameAgentRemovalTarget(agent, expected);
		})
	);
}
