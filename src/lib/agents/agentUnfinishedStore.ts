// Authoritative unfinished-agent state mirrored from each backend (#4859).
// Keyed by backend profile + agent ID so namesakes across local and SSH
// backends never collide.
import { create } from "zustand";
import { t } from "@/lib/i18n";
import {
	type AgentUnfinishedV1,
	dismissAgentUnfinished,
} from "@/lib/ipc/dureAgentUnfinished";

export function unfinishedKey(profileId: string, agentId: string): string {
	return `${profileId}:${agentId}`;
}

function sameWorktree(
	a: AgentUnfinishedV1["worktree"],
	b: AgentUnfinishedV1["worktree"],
): boolean {
	if (a === b) return true;
	if (!a || !b) return false;
	return (
		a.uncommittedFiles === b.uncommittedFiles &&
		a.unpushedCommits === b.unpushedCommits &&
		a.branch === b.branch
	);
}

function sameEntry(
	a: AgentUnfinishedV1 | undefined,
	b: AgentUnfinishedV1 | undefined,
): boolean {
	if (a === b) return true;
	if (!a || !b) return false;
	return (
		a.agentId === b.agentId &&
		a.episode === b.episode &&
		a.trigger === b.trigger &&
		a.cause === b.cause &&
		a.lastSentence === b.lastSentence &&
		a.observedAtMs === b.observedAtMs &&
		sameWorktree(a.worktree, b.worktree)
	);
}

export interface AgentUnfinishedState {
	readonly items: Readonly<Record<string, AgentUnfinishedV1>>;
	/** Active dismissal request by `unfinishedKey`, holding the episode being dismissed. */
	readonly dismissing: Readonly<Record<string, string>>;
	/** Last dismissal failure for the current episode, shown quietly on the bar. */
	readonly dismissError: Readonly<
		Record<string, { readonly episode: string; readonly message: string }>
	>;
	applyBatch(
		profileId: string,
		requestedIds: readonly string[],
		entries: ReadonlyMap<string, AgentUnfinishedV1>,
	): void;
	pruneKeys(validKeys: ReadonlySet<string>): void;
	dismiss(
		profileId: string,
		agentId: string,
		episode: string,
		dismissFn?: typeof dismissAgentUnfinished,
	): Promise<boolean>;
}

export const useAgentUnfinished = create<AgentUnfinishedState>((set, get) => ({
	items: {},
	dismissing: {},
	dismissError: {},

	applyBatch(profileId, requestedIds, entries) {
		const prev = get().items;
		let changed = false;
		const next: Record<string, AgentUnfinishedV1> = { ...prev };
		const prevErrors = get().dismissError;
		let errorsChanged = false;
		const nextErrors = { ...prevErrors };
		for (const agentId of requestedIds) {
			const key = unfinishedKey(profileId, agentId);
			const incoming = entries.get(agentId);
			if (sameEntry(prev[key], incoming)) continue;
			changed = true;
			if (incoming) {
				next[key] = incoming;
				if (prevErrors[key] && prevErrors[key].episode !== incoming.episode) {
					delete nextErrors[key];
					errorsChanged = true;
				}
			} else {
				delete next[key];
				if (prevErrors[key]) {
					delete nextErrors[key];
					errorsChanged = true;
				}
			}
		}
		if (!changed && !errorsChanged) return;
		set({
			...(changed ? { items: next } : {}),
			...(errorsChanged ? { dismissError: nextErrors } : {}),
		});
	},

	pruneKeys(validKeys) {
		const prev = get().items;
		const keys = Object.keys(prev);
		if (keys.every((key) => validKeys.has(key))) return;
		const next: Record<string, AgentUnfinishedV1> = {};
		for (const key of keys) {
			if (validKeys.has(key)) next[key] = prev[key];
		}
		set({ items: next });
	},

	async dismiss(
		profileId,
		agentId,
		episode,
		dismissFn = dismissAgentUnfinished,
	) {
		const key = unfinishedKey(profileId, agentId);
		if (get().dismissing[key] === episode) return false;
		set((state) => {
			const nextErrors = { ...state.dismissError };
			delete nextErrors[key];
			return {
				dismissing: { ...state.dismissing, [key]: episode },
				dismissError: nextErrors,
			};
		});
		try {
			await dismissFn(profileId, agentId, episode);
			set((state) => {
				const nextDismissing = { ...state.dismissing };
				if (nextDismissing[key] === episode) delete nextDismissing[key];
				const nextItems = { ...state.items };
				if (nextItems[key]?.episode === episode) delete nextItems[key];
				return { items: nextItems, dismissing: nextDismissing };
			});
			return true;
		} catch (error) {
			const message =
				error instanceof Error && error.message.trim().length > 0
					? error.message
					: t("work.unfinished.dismissFailed");
			set((state) => {
				const nextDismissing = { ...state.dismissing };
				if (nextDismissing[key] === episode) delete nextDismissing[key];
				return {
					dismissing: nextDismissing,
					dismissError: {
						...state.dismissError,
						[key]: { episode, message },
					},
				};
			});
			return false;
		}
	},
}));

/** Convenience selector for one agent's current unfinished-work notice. */
export function useAgentUnfinishedItem(
	profileId: string | undefined,
	agentId: string | undefined,
): AgentUnfinishedV1 | undefined {
	return useAgentUnfinished((state) =>
		profileId && agentId
			? state.items[unfinishedKey(profileId, agentId)]
			: undefined,
	);
}
