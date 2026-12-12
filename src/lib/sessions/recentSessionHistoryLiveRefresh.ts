import { providerConversationSourceKey } from "@/lib/agents/providerConversationRecords";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent, SshHostConfig } from "@/types";

/** Quiet time after the last observed event before one refresh runs. */
const RECENT_SESSION_HISTORY_LIVE_DEBOUNCE_MS = 1_500;

export interface RecentSessionHistoryLiveState {
	readonly sessionActivity: Record<string, { text: string; at?: number }>;
	readonly sessionAgentRuntimeState: Record<string, HmuxAgentRuntimeState>;
	readonly agents: readonly Pick<Agent, "sessionId" | "runtimeBinding">[];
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

/** Where a session's provider keeps its conversation, or `undefined` for every
 * source when the session is no agent with a known place, such as a shell in
 * which somebody started a CLI. */
function conversationSource(
	state: RecentSessionHistoryLiveState,
	sessionId: string,
): string | undefined {
	const binding = state.agents.find(
		(agent) => agent.sessionId === sessionId,
	)?.runtimeBinding;
	return (
		binding &&
		providerConversationSourceKey({
			executionLocation: binding.source,
			hostId: binding.hostId,
		})
	);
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
		sourceKey?: string,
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
	// `undefined` stands for every source at once.
	const changed = new Set<string | undefined>();
	const waiting = new Set<string | undefined>();
	const running = new Set<string | undefined>();

	const list = async (sourceKey: string | undefined) => {
		waiting.delete(sourceKey);
		running.add(sourceKey);
		try {
			await refresh(store.getState().sshHosts, sourceKey);
		} catch {
			// The resource records its own load error; a failed refresh keeps
			// the previous snapshot on screen.
		}
		running.delete(sourceKey);
		if (waiting.has(sourceKey)) void list(sourceKey);
	};

	const unsubscribe = store.subscribe(() => {
		const next = store.getState();
		const sessions = recentSessionHistoryTitleTransitions(previous, next);
		previous = next;
		if (sessions.length === 0) return;
		for (const sessionId of sessions) {
			changed.add(conversationSource(next, sessionId));
		}
		if (pending !== null) cancel(pending);
		pending = schedule(() => {
			pending = null;
			for (const sourceKey of changed.has(undefined) ? [undefined] : changed) {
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
