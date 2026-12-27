// Alerts for an agent the person started by hand in a free terminal. It has no
// Agent record, so the attention watch does not list it; its Host reports the
// same attention, and the same rules say when that is a new wait.

import {
	episodeNotificationBody,
	notifyTerminalEvent,
} from "@/lib/agents/agentAttentionNotifier";
import {
	type AgentAttentionSource,
	deriveAttentionResolution,
} from "@/lib/agents/agentAttentionWatch";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { useStore } from "@/store";

function freeTerminalSources(): AgentAttentionSource[] {
	const { agents, sessionAgentRuntimeObservers, sessionAgentRuntimeState } =
		useStore.getState();
	const agentSessions = new Set(
		agents.flatMap((agent) => [
			agent.sessionId,
			agent.runtimeBinding?.sessionId,
		]),
	);
	return Object.entries(sessionAgentRuntimeState).flatMap(
		([sessionId, hmux]) =>
			agentSessions.has(sessionId)
				? []
				: [
						{
							agentId: sessionId,
							sessionId,
							seatKey: sessionId,
							tiers: {
								hmux,
								hmuxObserved: hasSessionAgentRuntimeObservation(
									hmux,
									sessionAgentRuntimeObservers[sessionId],
								),
							},
						},
					],
	);
}

/** Runs in every window: only the window whose panes follow a terminal hears
 * its Host. Two that follow one for a moment send the same event id, which is
 * shown once. */
export function installTerminalAttentionNotifier(): () => void {
	let displayStates: ReadonlyMap<string, AgentDisplayState> = new Map();
	let approvalSignatures: ReadonlyMap<string, string> = new Map();
	const read = (baseline: boolean) => {
		const next = deriveAttentionResolution(
			displayStates,
			freeTerminalSources(),
			{},
			{ baseline, approvalSignatures },
		);
		displayStates = new Map(Object.entries(next.displayStates));
		approvalSignatures = next.approvalSignatures;
		for (const { agentId: sessionId, kind, eventId } of next.bumps) {
			// A finished turn alerts nothing by itself (#3124).
			if (kind === "done") continue;
			void notifyTerminalEvent(
				sessionId,
				kind,
				episodeNotificationBody(kind),
				eventId,
			);
		}
	};
	read(true);
	return useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
			state.sessionAgentRuntimeObservers !==
				previous.sessionAgentRuntimeObservers
		) {
			read(false);
		}
	});
}
