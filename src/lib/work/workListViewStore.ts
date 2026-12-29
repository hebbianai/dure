import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import { clientStorage } from "@/lib/persistence/clientStorage";
import {
	DEFAULT_WORK_LIST_VIEW_OPTIONS,
	resetWorkListViewOptions,
	sanitizeWorkListViewOptions,
	type WorkListBandKey,
	type WorkListFilterBy,
	type WorkListOrganizeBy,
	type WorkListSectionVisibility,
	type WorkListSortBy,
	type WorkListViewOptions,
} from "@/lib/work/workListViewOptions";
import { sectionName } from "@/lib/work/workSections";

const STORAGE_KEY = "dure-work-list-view";

export interface WorkListViewStore extends WorkListViewOptions {
	setOrganizeBy(organizeBy: WorkListOrganizeBy): void;
	setSortBy(sortBy: WorkListSortBy): void;
	setFilterBy(filterBy: WorkListFilterBy): void;
	toggleSection(
		section: keyof WorkListSectionVisibility,
		visible: boolean,
	): void;
	setShowPreviews(show: boolean): void;
	toggleBandFolded(band: WorkListBandKey): void;
	addCustomSection(rawName: string): string | undefined;
	removeCustomSection(name: string): void;
	resetView(): void;
}

export const useWorkListViewStore = create<WorkListViewStore>()(
	persist(
		(set) => ({
			...DEFAULT_WORK_LIST_VIEW_OPTIONS,
			setOrganizeBy: (organizeBy) => set({ organizeBy }),
			setSortBy: (sortBy) => set({ sortBy }),
			setFilterBy: (filterBy) => set({ filterBy }),
			toggleSection: (section, visible) =>
				set((state) => ({
					showSections: {
						...state.showSections,
						[section]: visible,
					},
				})),
			setShowPreviews: (showPreviews) => set({ showPreviews }),
			toggleBandFolded: (band) =>
				set((state) => {
					const next = { ...state.bandFolded };
					if (next[band]) delete next[band];
					else next[band] = true;
					return { bandFolded: next };
				}),
			addCustomSection: (rawName) => {
				const clean = sectionName(rawName);
				if (!clean) return undefined;
				set((state) =>
					state.customSections.includes(clean)
						? state
						: { customSections: [...state.customSections, clean] },
				);
				return clean;
			},
			removeCustomSection: (name) =>
				set((state) => ({
					customSections: state.customSections.filter((each) => each !== name),
				})),
			resetView: () => set((state) => resetWorkListViewOptions(state)),
		}),
		{
			name: STORAGE_KEY,
			version: 1,
			storage: createJSONStorage(() => clientStorage),
			partialize: (state): WorkListViewOptions => ({
				organizeBy: state.organizeBy,
				sortBy: state.sortBy,
				filterBy: state.filterBy,
				showSections: state.showSections,
				showPreviews: state.showPreviews,
				bandFolded: state.bandFolded,
				customSections: state.customSections,
			}),
			merge: (persisted, current) => ({
				...current,
				...sanitizeWorkListViewOptions(persisted),
			}),
		},
	),
);
