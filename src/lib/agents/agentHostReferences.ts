import type { Agent, Project } from "@/types";

/** The SSH Host an Agent runs on; undefined on this computer. A Chat agent has
 * no terminal binding to say so: it runs where its project is. */
export function agentSshHostId(
	agent: Pick<Agent, "runtimeBinding" | "projectId">,
	projects: readonly Pick<Project, "id" | "kind" | "sshHostId">[],
): string | undefined {
	const binding = agent.runtimeBinding;
	if (binding) return binding.source === "ssh" ? binding.hostId : undefined;
	const project = projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	return project?.kind === "ssh" ? project.sshHostId : undefined;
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

/** Typed SSH Host registrations required by one Agent runtime. A Chat agent
 * kept by its place has no binding and no project to name the Host: it is the
 * one its backend profile is of. */
export function agentHostReferenceIds(agent: Agent): ReadonlySet<string> {
	const binding = agent.runtimeBinding;
	if (binding)
		return new Set(
			binding.source === "ssh" && binding.hostId.length > 0
				? [binding.hostId]
				: [],
		);
	const profile = agent.interactionProfile;
	return new Set(
		keptByPlace(agent) &&
			profile?.kind === "structured_protocol" &&
			profile.backendProfileId !== "local"
			? [profile.backendProfileId]
			: [],
	);
}

export function agentReferencesHost(agent: Agent, hostId: string): boolean {
	return agentHostReferenceIds(agent).has(hostId);
}
