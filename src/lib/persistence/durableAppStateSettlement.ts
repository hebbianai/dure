import { durableChatSubmissionsStorage } from "@/lib/agents/chat/agentChatSubmissionStore";
import { omitRemovedAgentRecords } from "@/lib/agents/removedAgentRecords";
import { flushClientStorage } from "@/lib/persistence/clientStorage";
import {
	type DurableProjectionCleanupCandidates,
	type DurableProjectionDepartures,
	rehydrateDurableProjectionRuntime,
} from "@/lib/persistence/durableProjectionRuntimeCleanup";
import { flushAppStatsStorage } from "@/lib/settings/appStatsStorage";
import { rehydrateAppStoreFromDurableStorage, useStore } from "@/store";

/** Reconciles this WebView's latest projection and installs the durable result. */
export async function settleDurableAppState(
	additionalDepartures?: DurableProjectionCleanupCandidates,
): Promise<DurableProjectionDepartures> {
	const departures = await rehydrateDurableProjectionRuntime({
		current: useStore.getState,
		rehydrate: rehydrateAppStoreFromDurableStorage,
		...(additionalDepartures ? { additionalDepartures } : {}),
		remove: (removed) =>
			useStore.setState((state) => ({
				// Drafts belong to the conversation UI, so replacing its execution
				// registration does not retire text the user has not submitted.
				chatDrafts: Object.fromEntries(
					Object.entries(state.chatDrafts).filter(([agentId]) =>
						state.agents.some((agent) => agent.id === agentId),
					),
				),
				chatDraftMoves: Object.fromEntries(
					Object.entries(state.chatDraftMoves).filter(([agentId]) => state.agents.some((agent) => agent.id === agentId)),
				),
				...omitRemovedAgentRecords(
					state,
					removed.agentIds,
					removed.sessionIds,
				),
			})),
	});
	await Promise.all([
		flushAppStatsStorage().catch((error) => {
			console.warn("[app-stats] stats flush failed during settlement", error);
		}),
		durableChatSubmissionsStorage.flush(),
	]);
	await flushClientStorage().catch((error) => {
		console.warn("[client-storage] best-effort flush failed during settlement", error);
	});
	return departures;
}
