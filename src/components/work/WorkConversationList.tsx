import { ChevronRight } from "lucide-react";
import { useCallback, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { SidebarHairline } from "@/components/sidebar/SidebarItems";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { useDragEdgeScroll } from "@/components/work/useDragEdgeScroll";
import { useWorkConversations, type WorkRow } from "@/components/work/useWorkConversations";
import { useWorkFound } from "@/components/work/useWorkFound";
import { useWorkListProjection } from "@/components/work/useWorkListProjection";
import { useWorkStarts } from "@/components/work/useWorkStarts";
import { MemoWorkConversationRow } from "@/components/work/WorkConversationRow";
import { WorkFinishedBand } from "@/components/work/WorkFinishedBand";
import { WorkListBand } from "@/components/work/WorkListBand";
import {
	WorkListGroup,
	type WorkPinnedRowRender,
} from "@/components/work/WorkListGroup";
import { WorkAppRequests } from "@/components/work/WorkAppRequests";
import { WorkListHead } from "@/components/work/WorkListHead";
import { WorkMessageMatches } from "@/components/work/WorkMessageMatches";
import { WorkStarts } from "@/components/work/WorkStarts";
import { WorkWaitingQueueBand } from "@/components/work/WorkWaitingQueueBand";
import { useWorkStartQueueSshHosts } from "@/components/work/useWorkStartQueueAccounts";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useBackendStarting, useBackendStartTold } from "@/lib/platform/previousBackend";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { backendWaitWords } from "@/lib/work/conversationWait";
import { currentLang, subscribeLang, t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workShortIds } from "@/lib/work/workIdentity";
import {
	changeWorkRow,
	clearWorkReminder,
	pinWorkRow,
	placeWorkRowPin,
} from "@/lib/work/workListActions";
import {
	hasActiveWorkListFilter,
	type WorkProjectedGroup,
} from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	queuedEntryServerName,
	queueMatchesSearch,
	type QueuedWorkEntry,
} from "@/lib/work/workStartQueue";
import {
	allQueuedWorkEntries,
	useWorkStartQueueStore,
} from "@/lib/work/workStartQueueStore";
import { groupDropChange, rowChoices } from "@/lib/work/workSections";

/** The Work screen's left sidebar list (#2651): waiting items first, then
 * organized into Pinned, custom sections, collapsible Projects or Connections,
 * and optional Recents according to the user's sidebar view options. While
 * searching, every matching agent and conversation shows flat with nothing
 * folded away. */
export function WorkConversationList({ className }: { className?: string }) {
	const list = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
	const appsOpen = useWorkConversationStore((state) => state.appRequests.length > 0);
	const query = useWorkConversationStore((state) => state.query);
	const all = useWorkConversationStore((state) => state.all);
	const dragged = useWorkConversationStore((state) => state.dragged);
	const scrollViewportRef = useRef<HTMLDivElement>(null);
	const pinnedScrollRefreshRef = useRef<((clientY: number) => void) | null>(
		null,
	);
	useDragEdgeScroll(scrollViewportRef, (clientY) =>
		pinnedScrollRefreshRef.current?.(clientY),
	);
	const queueByProfile = useWorkStartQueueStore((state) => state.byProfile);
	const selectedQueueKey = useWorkStartQueueStore((state) => state.selectedKey);
	const queueCollapsed = useWorkStartQueueStore((state) => state.collapsed);
	const pendingRestores = useWorkStartQueueStore(
		(state) => state.pendingRestores,
	);
	const toggleQueueCollapsed = useWorkStartQueueStore(
		(state) => state.toggleCollapsed,
	);
	const showAll = useWorkConversationStore((state) => state.showAll);
	const select = useWorkConversationStore((state) => state.select);
	const leaveMatch = useWorkConversationStore((state) => state.leaveMatch);
	const toggleBandFolded = useWorkListViewStore(
		(state) => state.toggleBandFolded,
	);
	const removeCustomSection = useWorkListViewStore(
		(state) => state.removeCustomSection,
	);
	const setFilterBy = useWorkListViewStore((state) => state.setFilterBy);
	const { view, projected, projectOf, nameOf, stillFinished } = useWorkListProjection(list);
	// Read once for the whole list rather than subscribing per row.
	const needsPerson = useNeedsPerson();
	// Times say "Yesterday" from midnight on, and rows re-render on language switch.
	const day = useLocalDayTick();
	const lang = useSyncExternalStore(subscribeLang, currentLang, currentLang);
	const starts = useWorkStarts();
	const found = useWorkFound(list);
	const [showHidden, setShowHidden] = useState(false);
	const shortId = useMemo(() => workShortIds(list.every), [list.every]);
	const stableSectionNamesRef = useRef<readonly string[]>(projected.sectionNames);
	if (
		stableSectionNamesRef.current.length !== projected.sectionNames.length ||
		!stableSectionNamesRef.current.every(
			(name, index) => name === projected.sectionNames[index],
		)
	) {
		stableSectionNamesRef.current = projected.sectionNames;
	}
	const sectionNames = stableSectionNamesRef.current;
	const menu = useMemo(
		() => ({
			names: sectionNames,
			choices: list.choices,
			shortId,
		}),
		[sectionNames, list.choices, shortId],
	);
	const handleSelectRow = useCallback(
		(row: WorkRow) => {
			useWorkNewStore.getState().close();
			useWorkStartQueueStore.getState().clearSelection();
			clearWorkReminder(row);
			leaveMatch();
			select(row.key);
		},
		[leaveMatch, select],
	);

	const sshHosts = useWorkStartQueueSshHosts();
	const serverNameOf = useCallback(
		(entry: QueuedWorkEntry) =>
			queuedEntryServerName(
				entry.profileId,
				queueByProfile[entry.profileId]?.routeAuthority,
				sshHosts,
			),
		[queueByProfile, sshHosts],
	);
	const queuedEntries = useMemo(
		() => allQueuedWorkEntries(queueByProfile),
		[queueByProfile],
	);
	const visibleQueuedEntries = useMemo(
		() =>
			found && query !== null
				? queuedEntries.filter((entry) =>
						queueMatchesSearch(entry, query, serverNameOf(entry)),
					)
				: queuedEntries,
		[found, query, queuedEntries, serverNameOf],
	);
	const nowMs = Date.now();
	const activeQueueSelectedKey = newOpen ? null : selectedQueueKey;

	const isFilteredEmpty =
		!found &&
		hasActiveWorkListFilter(view) &&
		projected.visibleCount === 0 &&
		projected.totalBeforeFilter > 0;
	// Known to be empty only once this computer's backend was read (#4418).
	const startTold = useBackendStartTold(LOCAL_BACKEND_PROFILE);
	const backendStarting = useBackendStarting(LOCAL_BACKEND_PROFILE);
	const here = startTold
		? list.direct.sources.find(({ profile }) => profile === LOCAL_BACKEND_PROFILE)?.state
		: undefined;
	const unread = startTold && here !== "ready" && here !== "old";
	const failedHere = unread && !backendStarting && (here === "unreachable" || here === "busy") && here;
	const hasHidden = !found && projected.hidden.length > 0;
	const hasQueueBandContent =
		visibleQueuedEntries.length > 0 || pendingRestores.length > 0;
	const isTrulyEmpty =
		!found &&
		projected.visibleCount === 0 &&
		!hasHidden &&
		!isFilteredEmpty &&
		!hasQueueBandContent;

	// A row dropped on a group: into a section, out of one on its own
	// project's group, or onto a folded Pinned group to pin it. Connection and
	// Recents groups ignore drops; unfolded Pinned uses row-level placement.
	const dropOn = (group: WorkProjectedGroup<WorkRow>) => (key: string) => {
		if (group.kind === "pinned") {
			const row = list.every.find((each) => each.key === key);
			return row?.agent && row.agent.pinned === undefined
				? () => pinWorkRow(row, true)
				: undefined;
		}
		if (
			group.kind !== "section" &&
			group.kind !== "project" &&
			group.kind !== "other"
		) {
			return undefined;
		}
		const row = list.every.find((each) => each.key === key);
		const change = row && groupDropChange(row, list.choices, group, projectOf);
		return row && change
			? () =>
					void changeWorkRow(row, change).catch(() =>
						showErrorToast(t("work.row.saveFailed")),
					)
			: undefined;
	};

	const pinnedReorder = useMemo(
		() => ({
			rowByKey: (key: string) => list.every.find((each) => each.key === key),
			onPlace: placeWorkRowPin,
			registerScrollRefresh: (refresh: ((clientY: number) => void) | null) => {
				pinnedScrollRefreshRef.current = refresh;
			},
		}),
		[list.every],
	);

	const rowClassName = view.showPreviews
		? "[content-visibility:auto] [contain-intrinsic-size:auto_46px]"
		: "[content-visibility:auto] [contain-intrinsic-size:auto_28px]";

	const renderRow = (
		row: WorkRow,
		under = false,
		headedPinned = false,
		indented = false,
		pinRow?: WorkPinnedRowRender,
	) => (
		<li
			key={row.key}
			data-work-row-key={row.key}
			data-dragging={dragged === row.key || undefined}
			className={cn(
				// Pinned rows omit content-visibility so real row heights are measured
				// during drag and the edge drop line is never clipped by paint containment.
				pinRow ? "relative" : rowClassName,
				dragged === row.key && "opacity-45",
			)}
		>
			{pinRow?.dropLine && (
				<div
					aria-hidden="true"
					data-slot="work-pin-drop-line"
					data-drop-position={pinRow.dropLine}
					className={cn(
						"pointer-events-none absolute inset-x-1.5 z-10 flex items-center",
						pinRow.dropLine === "before" ? "-top-[3px]" : "-bottom-[3px]",
					)}
				>
					<span className="size-1.5 shrink-0 rounded-full bg-primary" />
					<span className="h-0.5 flex-1 rounded-full bg-primary" />
				</div>
			)}
			<MemoWorkConversationRow
				row={row}
				menu={menu}
				need={row.agent ? needsPerson.get(row.agent.id) : undefined}
				day={day}
				lang={lang}
				under={under}
				indented={indented}
				compact={!view.showPreviews}
				pinMark={!headedPinned}
				pinMove={pinRow?.pinMove}
				markedUnread={rowChoices(row, list.choices).markedUnread}
				selected={!newOpen && !appsOpen && !selectedQueueKey && row.key === list.selected?.key}
				onSelectRow={handleSelectRow}
			/>
		</li>
	);

	const renderGroup = (
		group: WorkProjectedGroup<WorkRow>,
		headed = projected.headed,
	) => (
		<WorkListGroup
			key={group.key}
			group={group}
			headed={headed}
			folded={headed && list.choices.folded[group.key] !== undefined}
			all={all}
			showAll={showAll}
			renderRow={(row, under, indented, pinRow) =>
				renderRow(row, under, headed && group.pinned === true, indented, pinRow)
			}
			dropOf={dropOn(group)}
			pinnedReorder={group.kind === "pinned" ? pinnedReorder : undefined}
			onRemoveSection={group.removable ? removeCustomSection : undefined}
		/>
	);

	const hasContentBelowQueue = Boolean(
		projected.urgent.length > 0 ||
			projected.pinnedGroup ||
			projected.sectionGroups.length > 0 ||
			projected.groupedBand ||
			projected.recentsGroup ||
			projected.finished.length > 0,
	);
	const hasContentBelowUrgent = Boolean(
		projected.pinnedGroup ||
			projected.sectionGroups.length > 0 ||
			projected.groupedBand ||
			projected.recentsGroup,
	);
	const hasContentAboveFinished = Boolean(
		projected.urgent.length > 0 ||
			projected.pinnedGroup ||
			projected.sectionGroups.length > 0 ||
			projected.groupedBand ||
			projected.recentsGroup,
	);
	const groupedRowCount =
		projected.groupedBand?.groups.reduce(
			(sum, group) => sum + group.rows.length,
			0,
		) ?? 0;

	return (
		<div
			data-slot="work-conversations"
			className={cn("flex min-h-0 min-w-0 flex-col", className)}
		>
			<WorkListHead collapsibleGroupKeys={projected.collapsibleGroupKeys} />
			<WorkAppRequests />
			{!found && <WorkStarts starts={starts} />}
			{isFilteredEmpty ? (
				<div className="flex flex-col items-start gap-2 px-3 py-3 text-meta text-muted-foreground">
					<p className="m-0">{t("work.list.view.noFilterMatches")}</p>
					<Button
						type="button"
						variant="ghost"
						size="xs"
						className="-ml-1.5 h-6 px-2 text-meta"
						onClick={() => setFilterBy("all")}
					>
						{t("work.list.view.clearFilter")}
					</Button>
				</div>
			) : isTrulyEmpty ? (
				starts.length === 0 ? (
					<div className="flex flex-col items-start gap-2 px-3 py-2 text-meta text-muted-foreground">
						<p className="m-0">
							{!unread
								? t("work.list.empty")
								: failedHere
									? backendWaitWords(failedHere)
									: t("work.conversation.reading")}
						</p>
						{failedHere && (
							<Button
								type="button"
								variant="ghost"
								size="xs"
								className="-ml-1.5 h-6 px-2 text-meta"
								onClick={() => directConversations().again(LOCAL_BACKEND_PROFILE)}
							>
								{t("common.retry")}
							</Button>
						)}
					</div>
				) : null
			) : (
				<SidebarScrollArea
					edgeFade
					viewportRef={scrollViewportRef}
					className="min-h-0 flex-1"
					viewportClassName="pt-1.5 pb-3"
				>
					{found ? (
						<>
							{visibleQueuedEntries.length > 0 && (
								<WorkWaitingQueueBand
									entries={visibleQueuedEntries}
									selectedKey={activeQueueSelectedKey}
									collapsed={false}
									nowMs={nowMs}
									lang={lang}
									serverNameOf={serverNameOf}
									onToggleCollapsed={toggleQueueCollapsed}
								/>
							)}
							{found.length > 0 && (
								<ul className="flex flex-col gap-px px-1.5">
									{found.map((row) => renderRow(row))}
								</ul>
							)}
							<WorkMessageMatches
								every={list.every}
								nameOf={nameOf}
								projectOf={projectOf}
								selected={newOpen || appsOpen || selectedQueueKey ? undefined : list.selected?.key}
								noAgents={found.length === 0 && visibleQueuedEntries.length === 0}
								onSelectRow={handleSelectRow}
							/>
						</>
					) : (
						<>
							{hasQueueBandContent && (
								<WorkWaitingQueueBand
									entries={visibleQueuedEntries}
									pendingRestores={pendingRestores}
									selectedKey={activeQueueSelectedKey}
									collapsed={queueCollapsed}
									nowMs={nowMs}
									lang={lang}
									serverNameOf={serverNameOf}
									onToggleCollapsed={toggleQueueCollapsed}
								/>
							)}
							{hasQueueBandContent && hasContentBelowQueue && (
								<SidebarHairline />
							)}
							{projected.urgent.length > 0 && (
								<ul className="flex flex-col gap-px px-1.5">
									{projected.urgent.map((row) => renderRow(row, projected.under.has(row.key)))}
								</ul>
							)}
							{projected.urgent.length > 0 && hasContentBelowUrgent && (
								<SidebarHairline />
							)}
							{projected.pinnedGroup && renderGroup(projected.pinnedGroup)}
							{projected.sectionGroups.map((group) => renderGroup(group))}
							{projected.groupedBand &&
								(projected.showGroupedBandHeader ? (
									<WorkListBand
										band={projected.groupedBand.key}
										label={t(
											projected.groupedBand.key === "connections"
												? "work.list.view.sectionConnections"
												: "work.list.view.sectionProjects",
										)}
										folded={Boolean(view.bandFolded[projected.groupedBand.key])}
										count={groupedRowCount}
										onToggle={() =>
											toggleBandFolded(
												projected.groupedBand?.key ?? "projects",
											)
										}
									>
										{projected.groupedBand.groups.map((group) =>
											renderGroup(group),
										)}
									</WorkListBand>
								) : (
									projected.groupedBand.groups.map((group) =>
										renderGroup(group),
									)
								))}
							{projected.recentsGroup &&
								Boolean(
									projected.pinnedGroup ||
										projected.sectionGroups.length > 0 ||
										projected.groupedBand,
								) && (
								<SidebarHairline className="mt-1.5" />
							)}
							{projected.recentsGroup && (
								<WorkListBand
									band="recents"
									label={t("work.list.view.sectionRecents")}
									folded={Boolean(view.bandFolded.recents)}
									count={projected.recentsGroup.rows.length}
									onToggle={() => toggleBandFolded("recents")}
								>
									{renderGroup(projected.recentsGroup, false)}
								</WorkListBand>
							)}
							{projected.finished.length > 0 && hasContentAboveFinished && (
								<SidebarHairline className="mt-1.5" />
							)}
							{projected.finished.length > 0 && (
								<WorkFinishedBand
									rows={projected.finished}
									stillFinished={stillFinished}
									renderRow={(row) => renderRow(row)}
									rowNameOf={nameOf}
								/>
							)}
						</>
					)}
					{hasHidden && (
						<>
							<button
								type="button"
								aria-expanded={showHidden}
								className="mx-1.5 mt-1.5 flex items-center gap-1 rounded-md px-2 py-1 text-meta text-muted-foreground transition-colors hover:bg-glass-tint-hover hover:text-foreground"
								onClick={() => setShowHidden(!showHidden)}
							>
								<ChevronRight
									aria-hidden="true"
									className={cn(
										"size-3 transition-transform duration-150",
										showHidden && "rotate-90",
									)}
								/>
								{t("work.row.hidden", { count: projected.hidden.length })}
							</button>
							{showHidden && (
								<ul className="flex flex-col gap-px px-1.5">
									{projected.hidden.map((row) => renderRow(row))}
								</ul>
							)}
						</>
					)}
				</SidebarScrollArea>
			)}
		</div>
	);
}
