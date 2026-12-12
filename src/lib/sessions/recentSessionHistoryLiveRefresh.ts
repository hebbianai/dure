import {
	listedConversationSourceKeys,
	providerConversationSourceKey,
} from "@/lib/agents/providerConversationSources";
import { providerConversationLocation } from "@/lib/agents/providerConversationTarget";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent, Project, SshHostConfig } from "@/types";

/** Quiet time after the last observed event before one refresh runs. */
const RECENT_SESSION_HISTORY_LIVE_DEBOUNCE_MS = 1_500;

export interface RecentSessionHistoryLiveState {
	readonly sessionActivity: Record<string, { text: string; at?: number }>;
	readonly sessionAgentRuntimeState: Record<string, HmuxAgentRuntimeState>;
	readonly agents: readonly Pick<
		Agent,
		"sessionId" | "projectId" | "runtimeBinding"
	>[];
	readonly projects: readonly Pick<Project, "id" | "kind" | "sshHostId">[];
	readonly sshHosts: readonly SshHostConfig[];
}

interface RecentSessionHistoryLiveStore {
	getState(): RecentSessionHistoryLiveState;
	subscribe(listener: () => void): () => void;
}

/** A submitted prompt or a completed turn is when a provider rewrites the
 * conversation title it stores on disk (Codex names a thread after its first
 * prompt and renames it once a summary exists; Claude rewrites its summary).
 * Both are already projected into the store, so the history snapshot the
 * unopened rows read is refreshed from those transitions instead of on a
 * timer. Returns the sessions such a transition happened in. */
export function recentSessionHistoryTitleTransitions(
	previous: RecentSessionHistoryLiveState,
	next: RecentSessionHistoryLiveState,
): string[] {
	const sessions = new Set<string>();
	if (previous.sessionActivity !== next.sessionActivity) {
		for (const [sessionId, entry] of Object.entries(next.sessionActivity)) {
			const before = previous.sessionActivity[sessionId];
			if (!before || before.text !== entry.text || before.at !== entry.at) {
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
 * the source a transition happened in is listed again, and never twice at
 * once: what changes meanwhile is listed when that read is done. One
 * subscription per app; the returned function stops it. */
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
		sourceKey: string,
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
	const waiting = new Set<string>();
	const running = new Set<string>();

	const list = async (sourceKey: string) => {
		waiting.delete(sourceKey);
		running.add(sourceKey);
		// The resource records its own load error and keeps what it knew.
		await refresh(store.getState().sshHosts, sourceKey).catch(() => {});
		running.delete(sourceKey);
		if (waiting.has(sourceKey)) void list(sourceKey);
	};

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
			for (const sourceKey of changed) {
				waiting.add(sourceKey);
				if (!running.has(sourceKey)) void list(sourceKey);
			}
			changed.clear();
		}, debounceMs);
	});
	return () => {
		unsubscribe();
		if (pending !== null) cancel(pending);
		pending = null;
		waiting.clear();
	};
}
