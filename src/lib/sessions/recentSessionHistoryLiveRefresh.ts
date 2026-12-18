import {
	listedConversationSourceKeys,
	providerConversationSourceKey,
} from "@/lib/agents/providerConversationSources";
import { providerConversationLocation } from "@/lib/agents/providerConversationTarget";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent, AgentActivity, Project, SshHostConfig } from "@/types";

/** Quiet time after the last observed event before one refresh runs. */
const RECENT_SESSION_HISTORY_LIVE_DEBOUNCE_MS = 1_500;

export interface RecentSessionHistoryLiveState {
	readonly sessionActivity: Record<string, { text: string; at?: number }>;
	readonly sessionAgentRuntimeState: Record<string, HmuxAgentRuntimeState>;
	readonly agentActivity: Readonly<Record<string, AgentActivity>>;
	readonly agents: readonly Pick<
		Agent,
		"id" | "sessionId" | "projectId" | "runtimeBinding"
	>[];
	readonly projects: readonly Pick<Project, "id" | "kind" | "sshHostId">[];
	readonly sshHosts: readonly SshHostConfig[];
}

interface RecentSessionHistoryLiveStore {
	getState(): RecentSessionHistoryLiveState;
	subscribe(listener: () => void): () => void;
}

function atWork(
	state: RecentSessionHistoryLiveState,
	sessionId: string,
): boolean {
	return state.agents.some(
		(agent) =>
			agent.sessionId === sessionId &&
			state.agentActivity[agent.id] === "working",
	);
}

/** A submitted prompt or a completed turn is when a provider rewrites the
 * conversation title it stores on disk (Codex names a thread after its first
 * prompt and renames it once a summary exists; Claude rewrites its summary).
 * Both are already projected into the store, so the history snapshot the
 * unopened rows read is refreshed from those transitions instead of on a
 * timer. The time of an agent at work is neither: a Chat's moves while its
 * words arrive. Returns the sessions such a transition happened in. */
export function recentSessionHistoryTitleTransitions(
	previous: RecentSessionHistoryLiveState,
	next: RecentSessionHistoryLiveState,
): string[] {
	const sessions = new Set<string>();
	if (previous.sessionActivity !== next.sessionActivity) {
		for (const [sessionId, entry] of Object.entries(next.sessionActivity)) {
			const before = previous.sessionActivity[sessionId];
			if (
				!before ||
				before.text !== entry.text ||
				(before.at !== entry.at && !atWork(next, sessionId))
			) {
				sessions.add(sessionId);
			}
		}
	}
	// A Chat has no Host runtime state: its pane reports its turns here.
	if (previous.agentActivity !== next.agentActivity) {
		for (const { id, sessionId } of next.agents) {
			if (
				previous.agentActivity[id] === "working" &&
				next.agentActivity[id] === "waiting"
			) {
				sessions.add(sessionId);
			}
		}
	}
	if (previous.sessionAgentRuntimeState !== next.sessionAgentRuntimeState) {
		for (const [sessionId, state] of Object.entries(
			next.sessionAgentRuntimeState,
		)) {
			const before = previous.sessionAgentRuntimeState[sessionId];
			if (!before) continue;
			if (
				(before.activity === "working" && state.activity === "waiting") ||
				(state.turnCompletedCount !== undefined &&
					before.turnCompletedCount !== state.turnCompletedCount)
			) {
				sessions.add(sessionId);
			}
		}
	}
	return [...sessions];
}

/** The sources that can hold a session's conversation: its agent's place, or
 * all of them when the session is no agent with a known place, such as a shell
 * in which somebody started a CLI. */
function conversationSourceKeys(
	state: RecentSessionHistoryLiveState,
	sessionId: string,
): string[] {
	const agent = state.agents.find(
		(candidate) => candidate.sessionId === sessionId,
	);
	const location =
		agent &&
		providerConversationLocation(
			agent,
			state.projects.find((project) => project.id === agent.projectId),
		);
	return location
		? [providerConversationSourceKey(location)]
		: listedConversationSourceKeys(state.sshHosts);
}

/** Subscribe the shared history resource to title-changing transitions. Only
 * the source a transition happened in is listed again. One subscription per
 * app; the returned function stops it. */
export function startRecentSessionHistoryLiveRefresh({
	store,
	refresh,
	debounceMs = RECENT_SESSION_HISTORY_LIVE_DEBOUNCE_MS,
	setTimeout: schedule = globalThis.setTimeout.bind(globalThis),
	clearTimeout: cancel = globalThis.clearTimeout.bind(globalThis),
}: {
	store: RecentSessionHistoryLiveStore;
	refresh: (
		hosts: readonly SshHostConfig[],
		sourceKeys: ReadonlySet<string>,
	) => Promise<void>;
	debounceMs?: number;
	setTimeout?: (
		callback: () => void,
		ms: number,
	) => ReturnType<typeof setTimeout>;
	clearTimeout?: (handle: ReturnType<typeof setTimeout>) => void;
}): () => void {
	let previous = store.getState();
	let pending: ReturnType<typeof setTimeout> | null = null;
	const changed = new Set<string>();
	const unsubscribe = store.subscribe(() => {
		const next = store.getState();
		const sessions = recentSessionHistoryTitleTransitions(previous, next);
		previous = next;
		if (sessions.length === 0) return;
		for (const sessionId of sessions) {
			for (const sourceKey of conversationSourceKeys(next, sessionId)) {
				changed.add(sourceKey);
			}
		}
		if (pending !== null) cancel(pending);
		pending = schedule(() => {
			pending = null;
			const sourceKeys = new Set(changed);
			changed.clear();
			// The resource records its own load error and keeps what it knew.
			void refresh(store.getState().sshHosts, sourceKeys).catch(() => {});
		}, debounceMs);
	});
	return () => {
		unsubscribe();
		if (pending !== null) cancel(pending);
		pending = null;
	};
}
