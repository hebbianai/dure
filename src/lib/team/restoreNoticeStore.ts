// What this device put away of a workspace's restore notice (#1402): the
// changes it told of, by id, so that it stays away for those very changes and
// a new one brings it back; and the line that says the host caught up, once
// seen. It survives a restart, since the device client tells what was lost
// again after one; and it forgets what a people answer no longer tells, so
// the same change lost once more is told again. Its own storage key, like the
// other folds.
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
	/** A people answer told `ids` (`restoreIds`): of what was put away, only
	 * what it still tells stays; and once it tells something, its end is told
	 * again too. */
	told(organization: OrganizationId, ids: readonly string[]): void;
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
			told: (organization, ids) =>
				set((state) => {
					const held = state.putAway[organization];
					const still = held?.filter((id) => ids.includes(id)) ?? [];
					const putAway =
						held === undefined || still.length === held.length
							? state.putAway
							: still.length
								? { ...state.putAway, [organization]: still }
								: without(state.putAway, organization);
					const endSeen =
						ids.length && state.endSeen[organization] ? without(state.endSeen, organization) : state.endSeen;
					return putAway === state.putAway && endSeen === state.endSeen ? state : { putAway, endSeen };
				}),
		}),
		{
			name: "dure-team-restore-notice",
			version: 1,
			storage: createReferenceAwareLocalStorage(),
			partialize: (state) => ({ putAway: state.putAway, endSeen: state.endSeen }),
		},
	),
);
