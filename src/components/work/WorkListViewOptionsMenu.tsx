import {
	ArrowUpDown,
	Filter,
	History,
	Layers,
	ListTree,
	Plus,
	RotateCcw,
	SlidersHorizontal,
} from "lucide-react";
import { useState } from "react";
import {
	type ListViewFooterAction,
	ListViewOptionsMenu,
	type ListViewOptionSection,
} from "@/components/common/ListViewOptionsMenu";
import { WorkSectionDialog } from "@/components/work/WorkSectionMenu";
import { t } from "@/lib/i18n";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import {
	hasActiveWorkListFilter,
	hasCustomWorkListView,
	type WorkListFilterBy,
	type WorkListOrganizeBy,
	type WorkListSortBy,
} from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";

const SHOW_PREVIEWS_VALUE = "previews";

/** Organize / sort / filter / section visibility menu for the Work sidebar,
 * reusing `ListViewOptionsMenu` and `WorkSectionDialog`. */
export function WorkListViewOptionsMenu({
	collapsibleGroupKeys = [],
}: {
	readonly collapsibleGroupKeys?: readonly string[];
}) {
	const organizeBy = useWorkListViewStore((state) => state.organizeBy);
	const sortBy = useWorkListViewStore((state) => state.sortBy);
	const filterBy = useWorkListViewStore((state) => state.filterBy);
	const showSections = useWorkListViewStore((state) => state.showSections);
	const showPreviews = useWorkListViewStore((state) => state.showPreviews);
	const bandFolded = useWorkListViewStore((state) => state.bandFolded);
	const customSections = useWorkListViewStore((state) => state.customSections);
	const setOrganizeBy = useWorkListViewStore((state) => state.setOrganizeBy);
	const setSortBy = useWorkListViewStore((state) => state.setSortBy);
	const setFilterBy = useWorkListViewStore((state) => state.setFilterBy);
	const toggleSection = useWorkListViewStore((state) => state.toggleSection);
	const setShowPreviews = useWorkListViewStore((state) => state.setShowPreviews);
	const addCustomSection = useWorkListViewStore(
		(state) => state.addCustomSection,
	);
	const resetView = useWorkListViewStore((state) => state.resetView);
	const folded = useWorkListChoices((state) => state.folded);
	const [creatingSection, setCreatingSection] = useState(false);

	const viewSnapshot = {
		organizeBy,
		sortBy,
		filterBy,
		showSections,
		showPreviews,
		bandFolded,
		customSections,
	};

	const hasActiveFilter = hasActiveWorkListFilter(viewSnapshot);
	const hasCustomView = hasCustomWorkListView(viewSnapshot);

	const canCollapseAll = collapsibleGroupKeys.some(
		(key) => folded[key] === undefined,
	);
	const canExpandAll = collapsibleGroupKeys.some(
		(key) => folded[key] !== undefined,
	);

	const setAllFolded = (shouldFold: boolean) => {
		useWorkListChoices.setState((choices) => {
			const next = { ...choices.folded };
			for (const key of collapsibleGroupKeys) {
				if (shouldFold) next[key] = "1";
				else delete next[key];
			}
			return { ...choices, folded: next };
		});
	};

	const showValues: string[] = [];
	if (showSections.pinned) showValues.push("pinned");
	if (organizeBy !== "list" && showSections.groups) showValues.push("groups");
	if (organizeBy === "list" || showSections.recents) showValues.push("recents");
	if (showPreviews) showValues.push(SHOW_PREVIEWS_VALUE);

	const showOptions = [
		{ value: "pinned", label: t("spaces.pane.pinned") },
		...(organizeBy !== "list"
			? [
					{
						value: "groups",
						label: t(
							organizeBy === "connection"
								? "work.list.view.sectionConnections"
								: "work.list.view.sectionProjects",
						),
					},
				]
			: []),
		...(organizeBy !== "list"
			? [{ value: "recents", label: t("work.list.view.sectionRecents") }]
			: []),
		{
			value: SHOW_PREVIEWS_VALUE,
			label: t("work.list.view.showPreviews"),
		},
	];

	const sections: ListViewOptionSection[] = [
		{
			id: "organize",
			label: t("work.list.view.organizeBy"),
			icon: ListTree,
			value: organizeBy,
			options: [
				{ value: "project", label: t("work.list.view.byProject") },
				{ value: "connection", label: t("work.list.view.byConnection") },
				{ value: "list", label: t("work.list.view.inOneList") },
			],
			onValueChange: (value) => setOrganizeBy(value as WorkListOrganizeBy),
		},
		{
			id: "sort",
			label: t("work.list.view.sortBy"),
			icon: ArrowUpDown,
			value: sortBy,
			options: [
				{ value: "recent", label: t("work.list.view.sortRecent") },
				{ value: "name", label: t("work.list.view.sortName") },
			],
			onValueChange: (value) => setSortBy(value as WorkListSortBy),
		},
		{
			id: "filter",
			label: t("work.list.view.filterBy"),
			icon: Filter,
			active: hasActiveFilter,
			value: filterBy,
			options: [
				{ value: "all", label: t("work.list.view.filterAll") },
				{ value: "attention", label: t("work.list.view.filterAttention") },
				{ value: "working", label: t("work.list.view.filterWorking") },
				{ value: "unread", label: t("work.list.view.filterUnread") },
			],
			onValueChange: (value) => setFilterBy(value as WorkListFilterBy),
		},
		{
			id: "show-sections",
			kind: "checkbox",
			label: t("work.list.view.showSections"),
			icon: Layers,
			values: showValues,
			contentClassName: "w-48",
			options: showOptions,
			onCheckedChange: (key, checked) => {
				if (key === SHOW_PREVIEWS_VALUE) {
					setShowPreviews(checked);
				} else if (key === "pinned" || key === "groups" || key === "recents") {
					toggleSection(key, checked);
				}
			},
		},
	];

	const footerActions: ListViewFooterAction[] = [
		{
			id: "new-section",
			label: t("work.row.create"),
			icon: Plus,
			onSelect: () => window.setTimeout(() => setCreatingSection(true), 0),
		},
		{
			id: "import-session",
			label: t("work.importSession.action"),
			icon: History,
			onSelect: () =>
				window.setTimeout(
					() => useWorkImportSessionStore.getState().openDialog(),
					0,
				),
		},
		...(hasCustomView
			? [
					{
						id: "reset-view",
						label: t("work.list.view.reset"),
						icon: RotateCcw,
						onSelect: resetView,
					},
				]
			: []),
	];

	return (
		<>
			<ListViewOptionsMenu
				label={t("work.list.view.label")}
				triggerIcon={SlidersHorizontal}
				contentClassName="w-52"
				sections={sections}
				hasActiveFilters={hasActiveFilter}
				canCollapseAll={canCollapseAll}
				canExpandAll={canExpandAll}
				collapseAllLabel={t("spaces.pane.collapseAll")}
				expandAllLabel={t("spaces.pane.expandAll")}
				onCollapseAll={() => setAllFolded(true)}
				onExpandAll={() => setAllFolded(false)}
				footerActions={footerActions}
			/>
			{creatingSection && (
				<WorkSectionDialog
					confirmLabel={t("work.list.view.createConfirm")}
					move={(name) => {
						addCustomSection(name);
					}}
					close={() => setCreatingSection(false)}
				/>
			)}
		</>
	);
}
