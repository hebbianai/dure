import { create } from "zustand";
import type {
	ComputerRoom,
	QueuedStartRestore,
	QueuedStartSummary,
} from "@/lib/ipc/dureAgentStartQueue";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	parseQueueItemKey,
	queueItemKey,
	type QueuedStartFieldPatch,
	type QueuedWorkEntry,
} from "./workStartQueue";

export interface BackendStartQueueState {
	readonly supported: boolean;
	readonly items: readonly QueuedStartSummary[];
	readonly room: ComputerRoom | null;
	readonly routeAuthority?: DureBackendRouteAuthorityV1;
}

/** A removed or replaced task whose re-enqueue has not been confirmed yet.
 * Keeps the task text, full restore payload, and stable `idempotencyKey` (`id`)
 * until re-enqueue succeeds or the user explicitly dismisses it. */
export interface PendingQueueRestore {
	readonly id: string;
	readonly profileId: string;
	readonly title: string;
	readonly previousPosition: number;
	readonly restore: QueuedStartRestore;
	readonly patch: QueuedStartFieldPatch;
	readonly error: string;
}

interface PendingDraftQueueKey {
	readonly fingerprint: string;
	readonly requestId: string;
}

interface WorkStartQueueState {
	byProfile: Readonly<Record<string, BackendStartQueueState>>;
	selectedKey: string | null;
	collapsed: boolean;
	pendingRestores: readonly PendingQueueRestore[];
	pendingDraftQueueKey: PendingDraftQueueKey | null;
	setProfileSnapshot(profileId: string, snapshot: BackendStartQueueState): void;
	removeProfile(profileId: string): void;
	select(key: string | null): void;
	clearSelection(): void;
	setCollapsed(collapsed: boolean): void;
	toggleCollapsed(): void;
	upsertPendingRestore(pending: PendingQueueRestore): void;
	removePendingRestore(id: string): void;
	setPendingDraftQueueKey(next: PendingDraftQueueKey | null): void;
	reset(): void;
}

const initialState = {
	byProfile: {} as Readonly<Record<string, BackendStartQueueState>>,
	selectedKey: null as string | null,
	collapsed: false,
	pendingRestores: [] as readonly PendingQueueRestore[],
	pendingDraftQueueKey: null as PendingDraftQueueKey | null,
};

/** Per-backend new-agent start queue snapshot and Work selection state.
 * Leaf store with no imports from other Work stores so selection cleanup stays cycle-free. */
export const useWorkStartQueueStore = create<WorkStartQueueState>((set) => ({
	...initialState,
	setProfileSnapshot: (profileId, snapshot) =>
		set((state) => {
			const nextByProfile = { ...state.byProfile, [profileId]: snapshot };
			let nextSelected = state.selectedKey;
			if (nextSelected) {
				const parsed = parseQueueItemKey(nextSelected);
				if (
					parsed?.profileId === profileId &&
					!snapshot.items.some((item) => item.queueId === parsed.queueId)
				) {
					nextSelected = null;
				}
			}
			return {
				byProfile: nextByProfile,
				selectedKey: nextSelected,
			};
		}),
	removeProfile: (profileId) =>
		set((state) => {
			if (!(profileId in state.byProfile)) return state;
			const nextByProfile = { ...state.byProfile };
			delete nextByProfile[profileId];
			const parsed = state.selectedKey
				? parseQueueItemKey(state.selectedKey)
				: null;
			return {
				byProfile: nextByProfile,
				selectedKey: parsed?.profileId === profileId ? null : state.selectedKey,
			};
		}),
	select: (selectedKey) => set({ selectedKey }),
	clearSelection: () =>
		set((state) => (state.selectedKey === null ? state : { selectedKey: null })),
	setCollapsed: (collapsed) => set({ collapsed }),
	toggleCollapsed: () => set((state) => ({ collapsed: !state.collapsed })),
	upsertPendingRestore: (pending) =>
		set((state) => {
			const index = state.pendingRestores.findIndex(
				(item) => item.id === pending.id,
			);
			if (index < 0) {
				return { pendingRestores: [...state.pendingRestores, pending] };
			}
			const next = [...state.pendingRestores];
			next[index] = pending;
			return { pendingRestores: next };
		}),
	removePendingRestore: (id) =>
		set((state) => {
			if (!state.pendingRestores.some((item) => item.id === id)) return state;
			return {
				pendingRestores: state.pendingRestores.filter((item) => item.id !== id),
			};
		}),
	setPendingDraftQueueKey: (pendingDraftQueueKey) =>
		set({ pendingDraftQueueKey }),
	reset: () => set(initialState),
}));

/** All waiting starts across watched backends: local computer first, then remote
 * backends sorted stably by profile id, preserving backend queue order within each. */
export function allQueuedWorkEntries(
	byProfile: Readonly<Record<string, BackendStartQueueState>>,
): QueuedWorkEntry[] {
	const profiles = Object.keys(byProfile).sort((a, b) => {
		if (a === LOCAL_BACKEND_PROFILE) return -1;
		if (b === LOCAL_BACKEND_PROFILE) return 1;
		return a.localeCompare(b);
	});
	const entries: QueuedWorkEntry[] = [];
	for (const profileId of profiles) {
		const snapshot = byProfile[profileId];
		if (!snapshot?.supported) continue;
		for (const item of snapshot.items) {
			entries.push({
				key: queueItemKey(profileId, item.queueId),
				profileId,
				item,
			});
		}
	}
	return entries;
}

export function selectedQueuedWorkEntry(
	state: Pick<WorkStartQueueState, "byProfile" | "selectedKey">,
): QueuedWorkEntry | null {
	if (!state.selectedKey) return null;
	const parsed = parseQueueItemKey(state.selectedKey);
	if (!parsed) return null;
	const snapshot = state.byProfile[parsed.profileId];
	if (!snapshot?.supported) return null;
	const item = snapshot.items.find((entry) => entry.queueId === parsed.queueId);
	if (!item) return null;
	return {
		key: state.selectedKey,
		profileId: parsed.profileId,
		item,
	};
}

export function isQueueSupportedOnProfile(
	byProfile: Readonly<Record<string, BackendStartQueueState>>,
	profileId: string | undefined,
): boolean {
	return Boolean(profileId && byProfile[profileId]?.supported);
}
