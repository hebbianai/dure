// What the backend that runs an Agent holds of it for every client, such as who
// manages it or whether the person muted it, changes there. This follows those
// changes on each backend an Agent runs on.

import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import type { DureAgentChangeEventV1 } from "@/lib/ipc/dureAgentChanges";

/** The fact changed on that backend for these Agents, or (none named) it may
 * have for any. */
export type AgentChangeListener = (
	profileId: string,
	agentIds?: readonly string[],
) => void;

export { agentManagerBackendProfileId };

/** Follows one fact's feed on each backend an Agent runs on; returns the stop.
 * A feed that opens names no Agent: a change made before was told to nobody
 * here. */
export function watchAgentChanges(
	subscribe: SubscribeBackendFeed<DureAgentChangeEventV1>,
	listener: AgentChangeListener,
): () => void {
	return installBackendProfileFeedWatch({
		profiles: (state) => {
			const profiles = new Set<string>();
			for (const agent of state.agents) {
				const profileId = agentManagerBackendProfileId(agent);
				if (profileId) profiles.add(profileId);
			}
			return profiles;
		},
		subscribe,
		apply: (profileId, event) =>
			listener(
				profileId,
				event.kind === "changed" ? event.agentIds : undefined,
			),
		opened: (profileId) => listener(profileId),
		withdraw: () => undefined,
	});
}
