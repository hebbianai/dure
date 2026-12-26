import { isAgentUnread, type useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { readAgentChatTail } from "@/lib/agents/chat/agentChatSessionRuntime";
import { nativeAgentChatRefreshCursor } from "@/lib/agents/chat/nativeAgentChat";
import { observedTurnCompleted } from "@/lib/agents/chat/observedRuntimeFacts";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { nativeFinalResponse } from "@/lib/agents/nativeFinalResponse";
import { readProviderConversationTranscript } from "@/lib/ipc/conversations";
import type { ListAgent, WorkConversationRow } from "@/lib/work/conversationList";
import { finishCandidate } from "@/lib/work/finishedAgents";
import type { WorkListChoices } from "@/lib/work/workSections";
import type { AppState } from "@/store";
import type { Agent } from "@/types";

type Attention = Pick<ReturnType<typeof useAgentAttention.getState>,
	"turns" | "watchedFinishes" | "readMarks" | "restingSince" | "waitsForLead">;
type Runtime = Pick<AppState, "sessionAgentRuntimeState" | "structuredAgentRuntimeTiers">;

interface TurnRead {
	version: object | string;
	read(): Promise<boolean>;
}

/** The same sources as Work's open conversation. A Chat feed record is
 * replaced on a change, including working -> waiting without a completion.
 * A Host's count alone cannot rule out an interrupted turn either. */
function turnRead(agent: Agent, runtime: Runtime, resting: boolean): TurnRead | false {
	const profile = agent.interactionProfile;
	if (profile) {
		const activity = runtime.structuredAgentRuntimeTiers[profile.backendProfileId]?.[agent.id];
		if (!activity || activity.interactionSessionId !== profile.interactionSessionId ||
			activity.activity !== "waiting" || activity.attention !== "none" || activity.wait ||
			activity.lifecycle === "starting") return false;
		return {
			version: activity,
			async read() {
				const page = await readAgentChatTail(profile);
				return !!page && page.binding.agentId === agent.id &&
					page.binding.interactionSessionId === profile.interactionSessionId &&
					page.binding.timelineEpoch === activity.timelineEpoch && observedTurnCompleted(page);
			},
		};
	}
	const host = runtime.sessionAgentRuntimeState[agent.sessionId];
	if (host && (host.activity === "working" || host.attention !== "none" || host.heldPrompts)) return false;
	const record = nativeConversationRecord(agent, host, resting ? "exited" : "waiting");
	if (!record) return false;
	const { source, terminalEpoch } = record;
	return {
		version: nativeAgentChatRefreshCursor({
			conversationId: source.conversationId, terminalEpoch,
			turnCompletedCount: host?.turnCompletedCount, working: false,
		}),
		async read() {
			const transcript = await readProviderConversationTranscript(source.provider, source.conversationId);
			return nativeFinalResponse(source, transcript) !== null;
		},
	};
}

/** Only candidates incur a read. False vetoes even an apparent exit, e.g.
 * a Chat with an unconfirmed cloud turn or an unread result. */
export function workTurnReads(
	rows: readonly WorkConversationRow<ListAgent & { app: Agent }>[],
	choices: WorkListChoices,
	states: Readonly<Record<string, AgentDisplayState | undefined>>,
	nowMs: number,
	runtime: Runtime,
	attention: Attention,
) {
	const reads = new Map<string, TurnRead | false>();
	for (const row of rows) {
		if (!row.agent) continue;
		const candidate = finishCandidate(row, choices, states, nowMs);
		if (!candidate) continue;
		const { app, id } = row.agent;
		if (attention.waitsForLead[id] || isAgentUnread(attention, id)) {
			reads.set(row.key, false);
		} else if (candidate === "quiet" || (app.interactionProfile && row.direct)) {
			reads.set(row.key, turnRead(app, runtime, attention.restingSince[id] !== undefined));
		}
	}
	return reads;
}

type WorkTurnReads = ReturnType<typeof workTurnReads>;
export type CompletedTurns = ReadonlyMap<string, TurnRead["version"]>;

/** One queue for the mounted list. Keep only the verdict per current
 * observation, including a negative answer. A list update replaces the
 * backlog without starting a second batch or accepting obsolete answers. */
export function createWorkTurnReader(publish: (completed: CompletedTurns) => void) {
	const checked = new Map<string, TurnRead>();
	const completed = new Map<string, TurnRead["version"]>();
	let pending: [string, TurnRead][] = [];
	let running = false;
	let mounted = false;

	async function drain() {
		running = true;
		while (pending.length) {
			const results = await Promise.all(pending.splice(0, 8).map(async ([key, request]) => {
				checked.set(key, request);
				const success = await request.read().catch(() => false);
				return { key, request, success };
			}));
			for (const { key, request, success } of results) {
				if (success && checked.get(key) === request) completed.set(key, request.version);
			}
			if (mounted) publish(new Map(completed));
		}
		running = false;
	}

	return (reads: WorkTurnReads) => {
		mounted = true;
		const size = completed.size;
		for (const [key, previous] of checked) {
			const next = reads.get(key);
			if (!next || previous.version !== next.version) {
				checked.delete(key);
				completed.delete(key);
			}
		}
		if (size !== completed.size) publish(new Map(completed));
		pending = [];
		for (const [key, request] of reads) {
			if (request && !checked.has(key)) pending.push([key, request]);
		}
		if (!running && pending.length) void drain();
		return () => { mounted = false; pending = []; };
	};
}

/** A late answer never applies to another turn or a replacement session. */
export function confirmedTurns(reads: WorkTurnReads, completed: CompletedTurns) {
	const turns = new Map<string, boolean>();
	for (const [key, request] of reads) {
		turns.set(key, !!request && completed.get(key) === request.version);
	}
	return turns;
}
