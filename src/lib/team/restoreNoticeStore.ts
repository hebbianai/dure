// What this device put away of a workspace's restore notice (#1402): the
// changes it told of, by id, so that it stays away for those very changes and
// a new one brings it back; and the line that says the host caught up, once
// seen. It survives a restart, since the device client tells what was lost
// again after one. Its own storage key, like the other folds.
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import type { OrganizationId } from "@/lib/team/teamModel";

interface RestoreNoticeMemory {
	/** By workspace: the ids of what was put away (`shownRestore`). */
	putAway: Readonly<Record<OrganizationId, readonly string[]>>;
	/** By workspace: the line that the host caught up was put away. */
	endSeen: Readonly<Record<OrganizationId, true>>;
	/** "Got it": everything the notice tells of now. */
	putAwayAll(organization: OrganizationId, ids: readonly string[]): void;
	/** An owner keeps one change as it is in that copy. */
	keepAsIs(organization: OrganizationId, id: string): void;
	seeEnd(organization: OrganizationId): void;
	/** A notice came again: its end is told again too. */
	restoredAgain(organization: OrganizationId): void;
}

const without = <Value>(record: Readonly<Record<string, Value>>, key: string) => {
	const { [key]: _gone, ...rest } = record;
	return rest;
};

export const useRestoreNoticeMemory = create<RestoreNoticeMemory>()(
	persist(
		(set) => ({
			putAway: {},
			endSeen: {},
			putAwayAll: (organization, ids) =>
				set((state) => ({ putAway: { ...state.putAway, [organization]: [...ids] } })),
			keepAsIs: (organization, id) =>
				set((state) => ({
					putAway: {
						...state.putAway,
						[organization]: [...new Set([...(state.putAway[organization] ?? []), id])],
					},
				})),
			seeEnd: (organization) =>
				set((state) => ({ endSeen: { ...state.endSeen, [organization]: true } })),
			restoredAgain: (organization) =>
				set((state) =>
					state.endSeen[organization] ? { endSeen: without(state.endSeen, organization) } : state,
				),
		}),
		{
			name: "dure-team-restore-notice",
			version: 1,
			storage: createReferenceAwareLocalStorage(),
			partialize: (state) => ({ putAway: state.putAway, endSeen: state.endSeen }),
		},
	),
);
