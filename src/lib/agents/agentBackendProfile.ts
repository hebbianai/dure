// Which backend runs an Agent, read from the Agent's own record. A leaf with
// no dependency but the record's type, so what is kept across launches can
// read it too.
import type { Agent } from "@/types";

/** The backend a terminal Agent's managed runtime runs on: its recorded
 * control plane, or the local one for records that predate the field. */
export function managedBackendProfileId(
	agent: Pick<Agent, "runtimeBinding">,
): string | undefined {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1") return undefined;
	return binding.source === "local"
		? (binding.backendProfileId ?? "local")
		: binding.backendProfileId;
}

/** The backend that keeps an Agent's manager link: the one its runtime runs
 * on. An Agent no backend runs has none. */
export function agentManagerBackendProfileId(
	agent: Pick<Agent, "runtimeBinding" | "interactionProfile">,
): string | undefined {
	const profile = agent.interactionProfile;
	return profile?.kind === "structured_protocol"
		? profile.backendProfileId
		: managedBackendProfileId(agent);
}

/** The backend that runs an Agent, as a direct conversation's source, its
 * row in the Work list, its pin and the notice feed name it: an Agent no
 * backend runs is the local one's. */
export function agentBackendProfileId(
	agent: Pick<Agent, "runtimeBinding" | "interactionProfile">,
): string {
	return agentManagerBackendProfileId(agent) ?? "local";
}

/** The backends whose notices this window shows: this computer's own, and
 * each one an Agent of this app runs on and every server Work remembers. */
export function noticeProfiles(
	state: { readonly agents: readonly Agent[] },
	sources: readonly { profile: string }[] = [],
): Set<string> {
	const profiles = new Set(["local"]);
	for (const agent of state.agents) profiles.add(agentBackendProfileId(agent));
	for (const source of sources) profiles.add(source.profile);
	return profiles;
}

export type BackendAgentTargetResolution =
	| { readonly kind: "match"; readonly agent: Agent }
	| { readonly kind: "missing" }
	| { readonly kind: "ambiguous"; readonly candidates: readonly Agent[] };

/** Thrown when more than one Agent record matches the requested target, so
 * callers decline without touching either agent and reuse the existing
 * runtime transition conflict reason (#2877). */
export class AmbiguousAgentRuntimeTargetError extends Error {
	constructor() {
		super("client_agent_runtime_transition_conflict");
		this.name = "AmbiguousAgentRuntimeTargetError";
	}
}

/** The backend profile that owns `agent`, or `undefined` when an SSH agent
 * has no recorded backend profile (never guessed as `local`). */
export function agentTargetBackendProfileId(
	agent: Agent,
	projects: readonly { readonly id: string; readonly kind: string }[],
): string | undefined {
	const managed = agentManagerBackendProfileId(agent);
	if (managed !== undefined) return managed;
	const project = projects.find((candidate) => candidate.id === agent.projectId);
	if (project?.kind === "ssh" || agent.runtimeBinding?.source === "ssh") {
		return undefined;
	}
	return "local";
}

/** Resolves one Agent by `(agentId, backendProfileId?)`. Matches both backend
 * and agent ID when `backendProfileId` is given, and reports `"ambiguous"`
 * whenever more than one candidate matches so mutations never silently act on
 * another host's agent with the same ID. */
export function resolveBackendAgentTarget(
	agents: readonly Agent[],
	projects: readonly { readonly id: string; readonly kind: string }[],
	agentId: string,
	backendProfileId?: string,
): BackendAgentTargetResolution {
	const byId = agents.filter((candidate) => candidate.id === agentId);
	if (byId.length === 0) return { kind: "missing" };
	const matches =
		backendProfileId === undefined
			? byId
			: byId.filter(
					(candidate) =>
						agentTargetBackendProfileId(candidate, projects) ===
						backendProfileId,
				);
	if (matches.length === 0) return { kind: "missing" };
	if (matches.length > 1) return { kind: "ambiguous", candidates: matches };
	return { kind: "match", agent: matches[0] };
}
