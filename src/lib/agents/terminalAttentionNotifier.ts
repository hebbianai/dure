// Alerts for an agent the person started by hand in a free terminal. It has no
// Agent record, so the attention watch does not list it; its Host reports the
// same attention, and the same rules say when that is a new wait.

import {
	type AgentWaitAlertKind,
	isWaitStateActive,
	MAX_TRACKED_AGENT_ALERTS,
} from "@/lib/agents/agentAlertWithdrawal";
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
import { systemWithdraw } from "@/lib/settings/notify";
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
	const tracked = new Map<
		string,
		{ sessionId: string; wait: AgentWaitAlertKind; settled: boolean }
	>();
	const withdrawSettled = (
		states: Readonly<Record<string, AgentDisplayState | undefined>>,
		replacedBySession: ReadonlyMap<string, string>,
	) => {
		const withdrawn: string[] = [];
		for (const [eventId, entry] of [...tracked]) {
			const current = states[entry.sessionId];
			const replaced =
				replacedBySession.has(entry.sessionId) &&
				replacedBySession.get(entry.sessionId) !== eventId;
			const left =
				current !== undefined &&
				current !== "unknown" &&
				!isWaitStateActive(entry.wait, current);
			if (!replaced && !left) continue;
			entry.settled = true;
			tracked.delete(eventId);
			withdrawn.push(eventId);
		}
		if (withdrawn.length > 0) void systemWithdraw(withdrawn);
	};
	const read = (baseline: boolean) => {
		const next = deriveAttentionResolution(
			displayStates,
			freeTerminalSources(),
			{},
			{ baseline, approvalSignatures },
		);
		displayStates = new Map(Object.entries(next.displayStates));
		approvalSignatures = next.approvalSignatures;
		const replacedBySession = new Map<string, string>();
		for (const bump of next.bumps) {
			if (bump.kind !== "done" && bump.eventId) {
				replacedBySession.set(bump.agentId, bump.eventId);
			}
		}
		withdrawSettled(next.displayStates, replacedBySession);
		for (const { agentId: sessionId, kind, eventId } of next.bumps) {
			// A finished turn alerts nothing by itself (#3124).
			if (kind === "done") continue;
			const entry = eventId ? { sessionId, wait: kind, settled: false } : undefined;
			if (eventId && entry) {
				tracked.delete(eventId);
				tracked.set(eventId, entry);
				while (tracked.size > MAX_TRACKED_AGENT_ALERTS) {
					const oldest = tracked.keys().next().value;
					if (oldest === undefined) break;
					tracked.delete(oldest);
				}
			}
			void notifyTerminalEvent(
				sessionId,
				kind,
				episodeNotificationBody(kind),
				eventId,
			).then((shown) => {
				if (!eventId || !entry) return;
				if (!shown && tracked.get(eventId) === entry) {
					tracked.delete(eventId);
				}
			});
		}
	};
	read(true);
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
			state.sessionAgentRuntimeObservers !==
				previous.sessionAgentRuntimeObservers
		) {
			read(false);
		}
	});
	return () => {
		unsubscribe();
		tracked.clear();
	};
}
