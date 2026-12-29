// Keeps one chat runtime tier subscription per backend profile that hosts
// this window's chat Agents, and withdraws a backend's tier the moment its
// subscription ends, so its Agents read `unknown` rather than a stale state.
// Installed beside the attention watch in every window, since each window
// resolves display states from its own store.

import {
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import { structuredAgentBackendProfiles } from "@/lib/agents/structuredAgentRuntime";
import {
	type DureAgentActivityEventV1,
	subscribeDureAgentActivity,
} from "@/lib/ipc/dureAgentActivity";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { useStore } from "@/store";

export function installStructuredAgentRuntimeWatch(
	subscribe: SubscribeBackendFeed<DureAgentActivityEventV1> = subscribeDureAgentActivity,
	work: Pick<DirectConversations, "getState" | "subscribe"> = directConversations(),
): () => void {
	const apply = (
		...update: Parameters<
			ReturnType<typeof useStore.getState>["applyStructuredAgentRuntime"]
		>
	) => useStore.getState().applyStructuredAgentRuntime(...update);
	return installBackendProfileFeedWatch({
		profiles: (state) => structuredAgentBackendProfiles(state.agents, work.getState().rows),
		onProfilesChanged: (reconcile) => work.subscribe(reconcile),
		subscribe,
		apply,
		withdraw: (profileId) => apply(profileId, null),
	});
}
