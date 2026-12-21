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
