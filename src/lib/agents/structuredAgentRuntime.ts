// The chat runtime's Host-like tier, as the attention watch reads it. A chat
// Agent has no Host: its backend reads its committed conversation and runtime
// projection, and one subscription per backend sends what every chat Agent
// there is doing (`dureAgentActivity.ts`). This maps that reading onto the
// Host state shape, so display states, attention episodes and completed turns
// come from the same resolver as a terminal Agent's.
//
// Pure: no store, i18n or React.

import { shallow } from "zustand/shallow";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	type AgentDisplayState,
	type AgentTierInputs,
	type HmuxStateInput,
	resolveAgentState,
} from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import type {
	DureAgentActivityV1,
	DureAgentActivityWaitV1,
} from "@/lib/ipc/dureAgentActivity";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { Agent, AgentActivity } from "@/types";

/** What one backend's tier holds, by Agent id. */
export type StructuredAgentRuntimeTier = Readonly<
	Record<string, DureAgentActivityV1>
>;

/** Each backend profile's tier, present only while its subscription is
 * live. A backend without one (older, unreachable, or not yet subscribed)
 * has no entry. */
export type StructuredAgentRuntimeTiers = Readonly<
	Record<string, StructuredAgentRuntimeTier>
>;

export type StructuredAgentRuntimeUpdate =
	| { kind: "snapshot"; agents: readonly DureAgentActivityV1[] }
	| {
			kind: "changes";
			changes: readonly DureAgentActivityV1[];
			removed: readonly string[];
	  };

/** A backend's tier after one subscription event: a snapshot replaces it,
 * changes apply on top of it. */
export function applyStructuredAgentRuntimeUpdate(
	tier: StructuredAgentRuntimeTier | undefined,
	update: StructuredAgentRuntimeUpdate,
): StructuredAgentRuntimeTier {
	if (update.kind === "snapshot") {
		return Object.fromEntries(
			update.agents.map((activity) => [activity.agentId, activity]),
		);
	}
	const next: Record<string, DureAgentActivityV1> = { ...tier };
	for (const agentId of update.removed) delete next[agentId];
	for (const activity of update.changes) next[activity.agentId] = activity;
	return next;
}

/** The Host state a chat Agent's reading stands for. The completed-turn
 * count is the row of the newest finished turn, so the watcher's counter
 * logic records one completed-turn episode per finished turn; a new timeline
 * is a new epoch, whose smaller rows reset that baseline. */
export function structuredAgentHmuxState(
	activity: DureAgentActivityV1,
): HmuxStateInput {
	return {
		terminalEpoch: `${activity.interactionSessionId}:${activity.timelineEpoch}`,
		lifecycle: activity.lifecycle,
		activity: activity.activity,
		attention: activity.attention,
		...(activity.attentionId === undefined
			? {}
			: { attentionId: activity.attentionId }),
		...(activity.attentionSinceUnixMs === undefined
			? {}
			: { attentionSinceUnixMs: activity.attentionSinceUnixMs }),
		...(activity.turnFailure === undefined
			? {}
			: { turnFailure: activity.turnFailure.reason }),
		...(activity.compactingSinceUnixMs !== undefined && { compactingSinceUnixMs: activity.compactingSinceUnixMs }),
		source: "provider_event",
		turnCompletedCount: activity.turnCompletedSequence,
	};
}

/** What its backend's reading says of a chat Agent's conversation: undefined
 * without one, for a reading of another conversation, and for an Agent on a
 * terminal. */
export function structuredAgentActivity(
	agent: Pick<Agent, "id" | "interactionProfile">,
	tiers: StructuredAgentRuntimeTiers,
): DureAgentActivityV1 | undefined {
	const profile = agent.interactionProfile;
	if (profile?.kind !== "structured_protocol") return undefined;
	const activity = tiers[profile.backendProfileId]?.[agent.id];
	return activity?.interactionSessionId === profile.interactionSessionId
		? activity
		: undefined;
}

/** Keep sidebar rows stable while neither observation has changed. */
export function createChatTurnTimes() {
	type Times = Pick<DureAgentActivityV1, "compactingSinceUnixMs" | "quietSinceUnixMs">;
	let previous = new Map<string, Times>();
	return (
		agents: readonly Pick<Agent, "id" | "interactionProfile">[],
		tiers: StructuredAgentRuntimeTiers,
	): ReadonlyMap<string, Times> => {
		const next = new Map<string, Times>();
		for (const agent of agents) {
			const reading = structuredAgentActivity(agent, tiers);
			if (!reading) continue;
			const { compactingSinceUnixMs, quietSinceUnixMs } = reading;
			if (compactingSinceUnixMs === undefined && quietSinceUnixMs === undefined) continue;
			const prior = previous.get(agent.id);
			const times = { compactingSinceUnixMs, quietSinceUnixMs };
			next.set(agent.id, prior && shallow(prior, times) ? prior : times);
		}
		if (!shallow(previous, next)) previous = next;
		return previous;
	};
}

/** The Host-like tier inputs of a chat Agent, or `undefined` for an Agent on
 * a terminal, whose Host owns them.
 *
 * With its backend's reading, the reading is the state. Without one (the
 * backend predates the tier, cannot be reached, or does not list the Agent),
 * an open pane's own presentation still shows, and an Agent with no pane
 * shows `unknown`: nothing proves it exited. */
export function structuredAgentTierInputs(
	agent: Pick<Agent, "id" | "interactionProfile">,
	tiers: StructuredAgentRuntimeTiers,
	/** The presentation lifecycle an open pane publishes, if any. */
	heuristic: AgentActivity | undefined,
): Pick<AgentTierInputs, "hmux" | "hmuxObserved"> | undefined {
	if (agent.interactionProfile?.kind !== "structured_protocol") return undefined;
	const activity = structuredAgentActivity(agent, tiers);
	if (activity) {
		return { hmux: structuredAgentHmuxState(activity), hmuxObserved: true };
	}
	return { hmuxObserved: heuristic === undefined ? false : undefined };
}

/** What a chat Agent's prompt waits on, with the attention that is that
 * wait, so one wait is one episode (#3475). */
export type StructuredAgentWait = DureAgentActivityWaitV1 & {
	readonly attentionId: string;
};

/** What a chat Agent's prompt waits on, as its backend's reading says
 * (#3475): undefined while it waits on nobody, for a backend that doesn't
 * say, for a reading of another conversation, and for an Agent on a
 * terminal. Each reading replaces the one before whole, so a reading
 * without a wait ends it. */
export function structuredAgentWait(
	agent: Pick<Agent, "id" | "interactionProfile">,
	tiers: StructuredAgentRuntimeTiers,
): StructuredAgentWait | undefined {
	const activity = structuredAgentActivity(agent, tiers);
	return activity?.wait && activity.attentionId !== undefined
		? { ...activity.wait, attentionId: activity.attentionId }
		: undefined;
}

/** What a backend's chat activity reading says an unlisted Chat agent's
 * display state is, resolved through the same state model as listed ones. */
export function structuredActivityDisplayState(
	activity: DureAgentActivityV1,
): AgentDisplayState {
	return resolveAgentState({
		hmux: structuredAgentHmuxState(activity),
		hmuxObserved: true,
	});
}

/** The chat session profile of an unlisted Chat agent from its backend's
 * live activity feed. */
export function unlistedChatProfile(
	backendProfileId: string,
	activity: Pick<DureAgentActivityV1, "interactionSessionId">,
): AgentStructuredInteractionProfileV1 {
	return {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId,
		interactionSessionId: activity.interactionSessionId,
	};
}

/** A Work direct conversation whose agent may run a chat session on
 * `source.profile` without a record in the app's own agent list. */
type UnlistedWorkConversation = Pick<TeamRecentConversation, "kind" | "with"> & {
	readonly source: { readonly profile: string };
};

/** The backend profiles that host the given chat Agents, plus any backend
 * with a live Work direct conversation whose agent isn't in the app's own
 * list yet: one tier subscription each. */
export function structuredAgentBackendProfiles(
	agents: readonly Partial<Pick<Agent, "id" | "interactionProfile" | "runtimeBinding">>[],
	directs: readonly UnlistedWorkConversation[] = [],
): Set<string> {
	const profiles = new Set<string>();
	const listed = new Set<string>();
	for (const agent of agents) {
		if (agent.id !== undefined) {
			listed.add(`${agentBackendProfileId(agent)}\n${agent.id}`);
		}
		if (agent.interactionProfile?.kind === "structured_protocol") {
			profiles.add(agent.interactionProfile.backendProfileId);
		}
	}
	for (const row of directs) {
		const agentId = liveDirectAgentId(row);
		if (!agentId) continue;
		if (!listed.has(`${row.source.profile}\n${agentId}`)) {
			profiles.add(row.source.profile);
		}
	}
	return profiles;
}
