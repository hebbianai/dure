// Authoritative unfinished-agent state mirrored from each backend (#4859).
// Keyed by backend profile + agent ID so namesakes across local and SSH
// backends never collide.
import { create } from "zustand";
import { t } from "@/lib/i18n";
import {
	type AgentUnfinishedV1,
	dismissAgentUnfinished,
} from "@/lib/ipc/dureAgentUnfinished";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import type { WorkClaimProgressV1 } from "@/lib/ipc/dureWorkClaims";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { claimRepositoryPath, parseClaimIssueNumber, useTeamGithubVersion, workTeamGithubCache } from "@/lib/work/workTeamGithub";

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
	/** One snapshot per profile, grouped by lead in claim order. */
	readonly progress: ReadonlyMap<string, ReadonlyMap<string, readonly WorkClaimProgressV1[]>>;
	applyProgress(profileId: string, items: readonly WorkClaimProgressV1[]): void;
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
	progress: new Map(),
	dismissing: {},
	dismissError: {},

	applyProgress(profileId, items) {
		const progress = new Map(get().progress);
		const leads = new Map<string, WorkClaimProgressV1[]>();
		for (const item of items) {
			const claims = leads.get(item.lead) ?? [];
			claims.push(item);
			leads.set(item.lead, claims);
		}
		for (const claims of leads.values()) claims.sort((a, b) => a.claimedAtMs - b.claimedAtMs);
		if (leads.size) progress.set(profileId, leads);
		else if (!progress.delete(profileId)) return;
		set({ progress });
	},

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
		const prevDismissing = get().dismissing;
		const prevErrors = get().dismissError;
		const itemKeys = Object.keys(prev);
		const dismissingKeys = Object.keys(prevDismissing);
		const errorKeys = Object.keys(prevErrors);
		const itemsChanged = itemKeys.some((key) => !validKeys.has(key));
		const dismissingChanged = dismissingKeys.some((key) => !validKeys.has(key));
		const errorsChanged = errorKeys.some((key) => !validKeys.has(key));
		if (!itemsChanged && !dismissingChanged && !errorsChanged) return;
		const next: Record<string, AgentUnfinishedV1> = {};
		if (itemsChanged) {
			for (const key of itemKeys) {
				if (validKeys.has(key)) next[key] = prev[key];
			}
		}
		const nextDismissing: Record<string, string> = {};
		if (dismissingChanged) {
			for (const key of dismissingKeys) {
				if (validKeys.has(key)) nextDismissing[key] = prevDismissing[key];
			}
		}
		const nextErrors: Record<
			string,
			{ readonly episode: string; readonly message: string }
		> = {};
		if (errorsChanged) {
			for (const key of errorKeys) {
				if (validKeys.has(key)) nextErrors[key] = prevErrors[key];
			}
		}
		set({
			...(itemsChanged ? { items: next } : {}),
			...(dismissingChanged ? { dismissing: nextDismissing } : {}),
			...(errorsChanged ? { dismissError: nextErrors } : {}),
		});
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
		} catch {
			const message = t("work.unfinished.dismissFailed");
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

export function useLeadProgress(profile: string | undefined, lead: string | undefined) {
	return useAgentUnfinished((state) =>
		profile && lead ? state.progress.get(profile)?.get(lead) : undefined,
	);
}

function unstaffed(profile: string, claim: WorkClaimProgressV1) {
	if (claim.state !== "no_worker") return false;
	// Only Team fetches issues. A server's checkout can have the very same path.
	if (profile !== LOCAL_BACKEND_PROFILE) return true;
	const number = parseClaimIssueNumber(claim.issue);
	return !number || !workTeamGithubCache.peekIssue(claimRepositoryPath(claim.repository), number)?.closed;
}

export function useUnstaffedClaims(profile: string | undefined, lead: string | undefined) {
	const claims = useLeadProgress(profile, lead);
	useTeamGithubVersion(profile === LOCAL_BACKEND_PROFILE && !!claims);
	return profile ? claims?.filter((claim) => unstaffed(profile, claim)) : undefined;
}

/** The list and its cleanup both leave a quiet lead with unstaffed work visible. */
export function unfinishedAgents({ items, progress }: AgentUnfinishedState) {
	const visible: Record<string, unknown> = { ...items };
	for (const [profile, leads] of progress) {
		for (const [lead, claims] of leads) {
			if (claims.some((claim) => unstaffed(profile, claim))) {
				visible[unfinishedKey(profile, lead)] = true;
			}
		}
	}
	return visible;
}
