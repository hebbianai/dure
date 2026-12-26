// Follows each backend's runtime changes for the Agents this window
// reconciles, so a change another client committed (a rehost from the CLI)
// reaches this window when the backend commits it, as the desktop's own
// rehost does. Each change becomes a refresh hint for the runtime projection
// reconciler, which reads the backend and projects what it says.

import { managedBackendProfileId, noticeProfiles } from "@/lib/agents/agentBackendProfile";
import {
	type AgentRuntimeProjectionRefreshHintV1,
	reconciledAgentBackendProfile,
} from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import {
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import {
	type DureAgentRuntimeChangeEventV1,
	subscribeDureAgentRuntimeChanges,
} from "@/lib/ipc/dureAgentRuntimeChanges";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

/** The reconciled Agents of this window, by backend profile. */
function agentsByProfile(state: StoreState): Map<string, string[]> {
	const byProfile = new Map<string, string[]>();
	for (const agent of state.agents) {
		const profileId = reconciledAgentBackendProfile(state, agent);
		if (profileId === undefined) continue;
		const agents = byProfile.get(profileId);
		if (agents) agents.push(agent.id);
		else byProfile.set(profileId, [agent.id]);
	}
	return byProfile;
}

export type RuntimeChanges = (profile: string, ids: readonly string[]) => void;

export function installAgentRuntimeChangeWatch(
	refresh: (hint: AgentRuntimeProjectionRefreshHintV1) => void,
	subscribe: SubscribeBackendFeed<DureAgentRuntimeChangeEventV1> = subscribeDureAgentRuntimeChanges,
	changed?: RuntimeChanges,
): () => void {
	// Each announcement is new evidence, even for an Agent read before.
	let announcement = 0;
	// Profiles whose feed ended: changes may have been missed until it reopens.
	const gaps = new Set<string>();
	const readAgain = (profileId: string, agentIds?: readonly string[]) => {
		const evidence = JSON.stringify([
			"backend_runtime_changed",
			++announcement,
		]);
		const shown = agentsByProfile(useStore.getState()).get(profileId) ?? [];
		const wanted = agentIds ? new Set(agentIds) : undefined;
		for (const agentId of shown) {
			if (wanted && !wanted.has(agentId)) continue;
			refresh({
				agentId,
				backendProfileId: profileId,
				evidence,
				origin: "backend",
			});
		}
	};
	// A child may be the first agent on a server Work knows.
	const work = changed && directConversations();
	return installBackendProfileFeedWatch({
		profiles: (state) => work ? noticeProfiles(state, work.getState().sources) : new Set(agentsByProfile(state).keys()),
		onProfilesChanged: work?.subscribe,
		subscribe,
		apply: (profileId, event) => {
			if (event.kind === "changed") changed?.(profileId, event.agentIds);
			readAgain(profileId, event.kind === "changed" ? event.agentIds : undefined);
		},
		opened: (profileId) => {
			if (gaps.delete(profileId)) return readAgain(profileId);
			// The census cannot report Chat moves or a restarted terminal's
			// schedule delivery. Inspect terminals that have a generation fence,
			// and an agent whose record shows a change kept for its rest: it
			// may have applied or ended while this window was not listening.
			const state = useStore.getState();
			const moved = state.agents
				.filter((agent) => agent.interactionProfile?.backendProfileId === profileId ||
					(agent.runtimeBinding?.runtime === "hmux_managed_v1" &&
						agent.runtimeBinding.stopFence &&
						managedBackendProfileId(agent) === profileId) ||
					(agent.atRest !== undefined &&
						reconciledAgentBackendProfile(state, agent) === profileId))
				.map((agent) => agent.id);
			if (moved.length) readAgain(profileId, moved);
		},
		withdraw: (profileId) => gaps.add(profileId),
	});
}
