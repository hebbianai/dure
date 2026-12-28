import { create } from "zustand";
import { persist } from "zustand/middleware";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

export type CollapsedGroupKeys = Readonly<Record<string, true>>;

interface SpacesCollapsedGroupsStore {
	collapsed: CollapsedGroupKeys;
	toggle: (key: string) => void;
}

/** Pure fold/unfold: removes the key when present, adds it otherwise. */
export function toggleCollapsedKey(
	collapsed: CollapsedGroupKeys,
	key: string,
): CollapsedGroupKeys {
	if (collapsed[key]) {
		const { [key]: _removed, ...rest } = collapsed;
		return rest;
	}
	return { ...collapsed, [key]: true };
}

/** Only well-formed persisted entries come back; anything else starts open. */
export function normalizeCollapsedKeys(raw: unknown): CollapsedGroupKeys {
	if (!raw || typeof raw !== "object") return {};
	const collapsed = (raw as { collapsed?: unknown }).collapsed;
	if (!collapsed || typeof collapsed !== "object") return {};
	const next: Record<string, true> = {};
	for (const [key, value] of Object.entries(collapsed)) {
		// Discard the retired queue and its per-repository folds.
		if (key === "unopened" || key.startsWith("unopened ")) continue;
		if (value === true) next[key] = true;
	}
	return next;
}

export const useSpacesCollapsedGroups = create<SpacesCollapsedGroupsStore>()(
	persist(
		(set) => ({
			collapsed: {},
			toggle: (key) =>
				set((state) => ({ collapsed: toggleCollapsedKey(state.collapsed, key) })),
		}),
		{
			name: "agent-ide-spaces-collapsed",
			version: 2,
			storage: createReferenceAwareLocalStorage(),
			partialize: (state) => ({ collapsed: state.collapsed }),
			migrate: (persisted) => ({ collapsed: normalizeCollapsedKeys(persisted) }),
			merge: (persisted, current) => ({
				...current,
				collapsed:
					persisted == null ? current.collapsed : normalizeCollapsedKeys(persisted),
			}),
		},
	),
);
