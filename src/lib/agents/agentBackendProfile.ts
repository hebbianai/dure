// Which backend runs an Agent, read from the Agent's own record. A leaf with
// no dependency but the record's type, so what is kept across launches can
// read it too.
import type { Agent } from "@/types";

/** The backend a terminal Agent's managed runtime runs on: its recorded
 * control plane, or the local one for records that predate the field. */
export function managedBackendProfileId(agent: Agent): string | undefined {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1") return undefined;
	return binding.source === "local"
		? (binding.backendProfileId ?? "local")
		: binding.backendProfileId;
}

/** The backend that keeps an Agent's manager link: the one its runtime runs
 * on. An Agent no backend runs has none. */
export function agentManagerBackendProfileId(agent: Agent): string | undefined {
	const profile = agent.interactionProfile;
	return profile?.kind === "structured_protocol"
		? profile.backendProfileId
		: managedBackendProfileId(agent);
}

/** The backend that runs an Agent, as a direct conversation's source, its
 * row in the Work list, its pin and the notice feed name it: an Agent no
 * backend runs is the local one's. */
export function agentBackendProfileId(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? "local";
}

/** The backends whose notices this window shows: this computer's own, and
 * each one an Agent of this app runs on. */
export function noticeProfiles(state: { readonly agents: readonly Agent[] }): Set<string> {
	const profiles = new Set(["local"]);
	for (const agent of state.agents) profiles.add(agentBackendProfileId(agent));
	return profiles;
}
