import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { Agent, Project } from "@/types";

/** The SSH Host an Agent runs on; undefined on this computer. A Chat agent has
 * no terminal binding to say so: it runs where its project is. One whose
 * project this app doesn't have runs where its backend is: on the Host
 * `hostIdByProfile` (`sshHostIdsByProfile`) has for its backend profile,
 * whose ID is never the Host's. Undefined, too, while that names none. */
export function agentSshHostId(
	agent: Pick<Agent, "runtimeBinding" | "projectId" | "interactionProfile">,
	projects: readonly Pick<Project, "id" | "kind" | "sshHostId">[],
	hostIdByProfile?: ReadonlyMap<string, string>,
): string | undefined {
	const binding = agent.runtimeBinding;
	if (binding) return binding.source === "ssh" ? binding.hostId : undefined;
	const project = projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	if (project) return project.kind === "ssh" ? project.sshHostId : undefined;
	const profileId = agentManagerBackendProfileId(agent);
	return profileId === undefined ? undefined : hostIdByProfile?.get(profileId);
}

/** The backend profile that alone says which SSH Host an Agent is on: its
 * server is not known until this computer's catalog is read. Undefined for
 * one whose terminal or project says it, and for one on this computer's own
 * backend, whose profile ID no server's can be. */
export function agentHostProfileId(
	agent: Parameters<typeof agentSshHostId>[0],
	projects: Parameters<typeof agentSshHostId>[1],
): string | undefined {
	if (agentLocation(agent, projects) !== undefined) return undefined;
	const profileId = agentManagerBackendProfileId(agent);
	return profileId === "local" ? undefined : profileId;
}

/** Where an Agent runs: on this computer (no `hostId`) or on an SSH Host.
 * Undefined for one that names neither a runtime nor a known project: it
 * runs nowhere we know. */
export function agentLocation(
	agent: Parameters<typeof agentSshHostId>[0],
	projects: Parameters<typeof agentSshHostId>[1],
): { hostId?: string } | undefined {
	if (
		!agent.runtimeBinding &&
		!projects.some((project) => project.id === agent.projectId)
	)
		return undefined;
	const hostId = agentSshHostId(agent, projects);
	return hostId === undefined ? {} : { hostId };
}

/** Whether an Agent runs in the place a provider conversation is kept. */
export function agentRunsWhere(
	agent: Parameters<typeof agentSshHostId>[0],
	projects: Parameters<typeof agentSshHostId>[1],
	place: { executionLocation: "local" | "ssh"; hostId?: string },
): boolean {
	const location = agentLocation(agent, projects);
	if (!location) return false;
	return place.executionLocation === "local"
		? location.hostId === undefined
		: location.hostId !== undefined && location.hostId === place.hostId;
}

/** An Agent of a project this app hasn't added is kept by its place alone,
 * under its own ID in place of a project's (#3622). */
export function keptByPlace(agent: Pick<Agent, "id" | "projectId">): boolean {
	return agent.projectId === agent.id;
}

/** Typed SSH Host registrations required by one Agent runtime. A Chat agent's
 * needs none: its backend profile reaches it. Where an Agent runs is
 * `agentSshHostId`'s to say. */
export function agentHostReferenceIds(agent: Agent): ReadonlySet<string> {
	const binding = agent.runtimeBinding;
	return new Set(
		binding?.source === "ssh" && binding.hostId.length > 0
			? [binding.hostId]
			: [],
	);
}

/** Whether an Agent itself says it runs on SSH Host `hostId`, by its terminal
 * or its backend, and not through a project of this app. */
export function agentReferencesHost(
	agent: Agent,
	hostId: string,
	projects: Parameters<typeof agentSshHostId>[1],
	hostIdByProfile: ReadonlyMap<string, string>,
): boolean {
	return (
		(agent.runtimeBinding !== undefined ||
			!projects.some((project) => project.id === agent.projectId)) &&
		agentSshHostId(agent, projects, hostIdByProfile) === hostId
	);
}
