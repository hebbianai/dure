import {
	type KeyboardEvent,
	type MouseEvent,
	type ReactNode,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
} from "react";
import { AgentManagerMenuItems } from "@/components/agents/AgentManagerMenu";
import {
	type AgentListRowVariant,
	AgentRow,
} from "@/components/agents/AgentRow";
import { useAgentManagedSummary } from "@/components/agents/useAgentRelations";
import {
	useAgentProjectName,
	useAgentRowFacts,
} from "@/components/agents/useAgentRowFacts";
import { useAgentAttentionPlacement } from "@/components/agents/useNextUp";
import { SectionHeaderRow } from "@/components/sidebar/SidebarItems";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { Segmented } from "@/components/ui/segmented";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { Disclosure } from "@/components/ui/disclosure";
import {
	useWorkView,
	type WorkShellEntry,
	type WorkView,
	workShellRowFacts,
} from "@/components/work/useWorkView";
import { agentRowModel } from "@/lib/agents/agentRowModel";
import { t } from "@/lib/i18n";
import { useHeldWhilePresent } from "@/lib/ui/heldWhilePresent";
import {
	type PickedRun,
	pickedRuns,
	rowClickOf,
	rowPicksTargets,
} from "@/lib/ui/rowPicks";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { cn } from "@/lib/utils";
import { focusWorkListRow, workListRowKey } from "@/lib/work/workListFocus";
import {
	type WorkDepth,
	type WorkListFold,
	type WorkListFoldKind,
	type WorkListRow,
	workListDrawnRows,
	workListFoldKeys,
} from "@/lib/work/workViewList";
import { useWorkViewStore } from "@/lib/work/workViewStore";

/** How far one level of nesting indents a row under its manager. */
const LEVEL_INDENT_PX = 12;

/** What each fold is called. Idle and finished work stay quiet, at the group
 * heading's tone; today's results read like the rows. */
const FOLD_LOOK: Readonly<
	Record<WorkListFoldKind, { readonly labelKey: string; readonly quiet: boolean }>
> = {
	idle: { labelKey: "work.list.idle", quiet: true },
	ended: { labelKey: "work.list.ended", quiet: true },
	resultsToday: { labelKey: "work.list.resultsToday", quiet: false },
};

/** The Work view's list: every agent in every project and on every backend,
 * what needs a person at any depth with its path, each group's idle and ended
 * agents and today's results, folded. Selecting a row only changes the
 * selection: it mounts no terminal, opens no pane and acknowledges nothing.
 * Cmd/Ctrl- and Shift-click pick rows to move together, and Esc lets them go.
 * While the pointer or focus is in the list its arrangement holds still. */
export function WorkList({ className }: { className?: string }) {
	const view = useWorkView();
	const { value: list, region, presence } = useHeldWhilePresent(view.list);
	const selected = useWorkViewStore((state) => state.selected);
	const picks = useWorkViewStore((state) => state.picks);
	const select = useWorkViewStore((state) => state.select);
	const clickRow = useWorkViewStore((state) => state.click);
	const keepPicksWithin = useWorkViewStore((state) => state.keepPicksWithin);
	const clearPicks = useWorkViewStore((state) => state.clearPicks);
	const openFolds = useWorkViewStore((state) => state.openFolds);
	const grouping = useWorkViewStore((state) => state.grouping);
	const scroller = useRef<HTMLDivElement>(null);
	const empty = list.groups.length === 0;
	const listFolds = workListFoldKeys(list);
	// The rows on screen as drawn, a row shown twice at each place, and each
	// row once for keyboard movement.
	const drawnRows = useMemo(
		() => workListDrawnRows(list, openFolds),
		[list, openFolds],
	);
	const drawn = useMemo(() => drawnRows.map((row) => row.key), [drawnRows]);
	const order = useMemo(() => [...new Set(drawn)], [drawn]);
	useLayoutEffect(() => keepPicksWithin(order), [order, keepPicksWithin]);

	const onClick = (row: WorkListRow, event: MouseEvent) => {
		const clicked = { key: row.key, at: drawnRows.indexOf(row) };
		const click = rowClickOf(event, picks.anchor, drawn);
		if (click !== "plain") event.preventDefault();
		clickRow(clicked, click, drawn);
	};
	const selection: WorkRowSelection = {
		selected,
		picked: picks.keys,
		onClick,
		onMoved: clearPicks,
	};
	const rows = (listed: readonly WorkListRow[], headingProject?: string) => (
		<WorkRows
			rows={listed}
			view={view}
			selection={selection}
			headingProject={headingProject}
		/>
	);

	const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
		// A row's menu is portaled outside the list, but React bubbles its keys
		// here; they are the menu's.
		if (
			event.defaultPrevented ||
			!event.currentTarget.contains(event.target as Node)
		) {
			return;
		}
		if (picks.keys.size > 0 && isUnclaimedEscape(event.nativeEvent)) {
			event.preventDefault();
			clearPicks();
			return;
		}
		if (order.length === 0) return;
		// From the focused row, which a closed column hands focus back to with
		// nothing selected; otherwise from the selection.
		const from = workListRowKey(event.target) ?? selected;
		const index = from === null ? -1 : order.indexOf(from);
		const next =
			event.key === "ArrowDown"
				? order[Math.min(order.length - 1, index + 1)]
				: event.key === "ArrowUp"
					? order[Math.max(0, index - 1)]
					: event.key === "Home"
						? order[0]
						: event.key === "End"
							? order[order.length - 1]
							: undefined;
		if (next === undefined) return;
		event.preventDefault();
		select(next);
		focusWorkListRow(scroller.current, [next]);
	};

	return (
		<div
			data-slot="work-list"
			className={cn("flex min-h-0 min-w-0 flex-col", className)}
		>
			<SectionHeaderRow
				as="h2"
				className="shrink-0"
				label={t("work.title")}
			/>
			<WorkListOptions />
			{empty ? (
				<p className="px-3 py-2 text-meta text-muted-foreground">
					{t("work.list.empty")}
				</p>
			) : (
				<SidebarScrollArea
					edgeFade
					className="min-h-0 flex-1"
					viewportClassName="pb-3"
					viewportRef={scroller}
				>
					{/* Arrow keys, Home and End move the selection between the rows;
					    Esc lets the picks go. */}
					{/* WebKit focuses no button on a click, so the list takes focus
					    itself, and Esc after a mouse pick reaches it. */}
					<div
						ref={region}
						tabIndex={-1}
						className="px-1.5 outline-none"
						onKeyDown={onKeyDown}
						{...presence}
					>
						{list.needsYou.length > 0 && (
							<WorkSection heading={t("agents.nextUp.needsYou")}>
								{rows(list.needsYou)}
							</WorkSection>
						)}
						{list.groups.map((group) => {
							// Grouped by project, the heading names the project its
							// rows would otherwise each repeat.
							const project =
								grouping === "project" ? group.projectName : undefined;
							return (
								<WorkSection
									key={group.key}
									heading={
										grouping === "none"
											? undefined
											: (group.projectName ?? t("work.list.noProject"))
									}
								>
									{rows(group.rows, project)}
									{group.folds.map((fold) => (
										<WorkFold key={fold.key} fold={fold} listFolds={listFolds}>
											{rows(fold.rows, project)}
										</WorkFold>
									))}
								</WorkSection>
							);
						})}
						<WorkFold fold={list.resultsToday} listFolds={listFolds}>
							{rows(list.resultsToday.rows)}
						</WorkFold>
					</div>
				</SidebarScrollArea>
			)}
		</div>
	);
}

function WorkListOptions() {
	const depth = useWorkViewStore((state) => state.depth);
	const setDepth = useWorkViewStore((state) => state.setDepth);
	const grouping = useWorkViewStore((state) => state.grouping);
	const setGrouping = useWorkViewStore((state) => state.setGrouping);
	return (
		<div className="flex shrink-0 items-center gap-2 px-3 pt-1 pb-2">
			<Segmented<WorkDepth>
				variant="pills"
				size="sm"
				className="min-w-0 flex-1"
				aria-label={t("work.list.depth")}
				value={depth}
				onChange={setDepth}
				options={[
					{ value: "top", label: t("work.list.topLevel") },
					{ value: "all", label: t("work.list.expandAll") },
				]}
			/>
			<button
				type="button"
				aria-pressed={grouping === "project"}
				className={cn(
					"h-6 shrink-0 rounded-md px-2 text-meta outline-none transition-colors focus-visible:ring-1 focus-visible:ring-ring",
					grouping === "project"
						? "bg-glass-tint-selected text-foreground"
						: "text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground",
				)}
				onClick={() => setGrouping(grouping === "project" ? "none" : "project")}
			>
				{t("work.list.byProject")}
			</button>
		</div>
	);
}

function WorkSection({
	heading,
	children,
}: {
	/** Absent for the one list shown without grouping. */
	heading: string | undefined;
	children: ReactNode;
}) {
	const headingId = useId();
	const labelled = heading !== undefined;
	return (
		<section
			aria-labelledby={labelled ? headingId : undefined}
			className="pb-1"
		>
			{labelled && (
				<h3
					id={headingId}
					className="flex h-7 items-center px-2 text-meta font-medium text-muted-foreground"
				>
					{heading}
				</h3>
			)}
			{children}
		</section>
	);
}

/** A folded part of the list, labelled with how many rows it holds, open
 * while the person keeps it open; absent when it holds none. Its summary
 * stands as tall as a section heading, its chevron on the rows' dot column
 * and its label on their title column; the rows it reveals line up with the
 * rows above. */
function WorkFold({
	fold,
	listFolds,
	children,
}: {
	fold: WorkListFold;
	/** Every fold the list has now; a saved key matching none is dropped. */
	listFolds: readonly string[];
	children: ReactNode;
}) {
	const open = useWorkViewStore((state) => state.openFolds.includes(fold.key));
	const setFoldOpen = useWorkViewStore((state) => state.setFoldOpen);
	if (fold.rows.length === 0) return null;
	const look = FOLD_LOOK[fold.kind];
	return (
		<Disclosure
			size="meta"
			summaryClassName={cn(
				"h-7 px-1.5",
				look.quiet && "text-muted-foreground hover:text-foreground",
			)}
			bodyClassName="mt-0 pl-0"
			open={open}
			onOpenChange={(next) => setFoldOpen(fold.key, next, listFolds)}
			label={`${t(look.labelKey)} · ${fold.rows.length}`}
		>
			{children}
		</Disclosure>
	);
}

/** What the list's rows show of the selection and the picks, and where a
 * click on one goes. */
interface WorkRowSelection {
	readonly selected: string | null;
	readonly picked: ReadonlySet<string>;
	readonly onClick: (row: WorkListRow, event: MouseEvent) => void;
	/** After a row's menu moved agents. */
	readonly onMoved: () => void;
}

/** Rows in reading order; absent when there are none. */
function WorkRows({
	rows,
	view,
	selection,
	headingProject,
}: {
	rows: readonly WorkListRow[];
	view: WorkView;
	selection: WorkRowSelection;
	/** The project the rows' section heading names, if it names one. */
	headingProject?: string;
}) {
	if (rows.length === 0) return null;
	// The rows of one list follow each other: adjacent picks are one surface.
	const runs = pickedRuns(rows, selection.picked);
	return (
		<ul>
			{rows.map((row) => (
				<WorkRow
					key={row.key}
					row={row}
					view={view}
					selection={selection}
					pickedRun={runs.get(row.key)}
					headingProject={headingProject}
				/>
			))}
		</ul>
	);
}

function WorkRow({
	row,
	view,
	selection,
	pickedRun,
	headingProject,
}: {
	row: WorkListRow;
	view: WorkView;
	selection: WorkRowSelection;
	pickedRun: PickedRun | undefined;
	headingProject: string | undefined;
}) {
	const shell = view.shells.get(row.key);
	const selected = selection.selected === row.key;
	// This copy of the row: a row drawn twice ranges from where it was clicked.
	const onSelect = (_key: string, event: MouseEvent) =>
		selection.onClick(row, event);
	return (
		<li style={row.level > 0 ? { paddingLeft: row.level * LEVEL_INDENT_PX } : undefined}>
			{shell ? (
				<WorkShellRow
					shell={shell}
					selected={selected}
					picked={pickedRun}
					onSelect={onSelect}
				/>
			) : (
				<WorkAgentRow
					agentId={row.key}
					under={row.under}
					headingProject={headingProject}
					spaceName={view.spaceNames.get(row.key)}
					dayStart={view.dayStart}
					selected={selected}
					picks={selection.picked}
					pickedRun={pickedRun}
					onSelect={onSelect}
					onMoved={selection.onMoved}
				/>
			)}
		</li>
	);
}

const NO_PICKS: ReadonlySet<string> = new Set();

/** One Agent's row, reporting it the way every row does, with the Work
 * view's result window: a result since the start of the day. Under its
 * manager (Expand all, or a detail's managed list) the indentation or the
 * list shows the path, so the row names only the managers below that one,
 * and the manager's project, or its section heading's, is not repeated.
 * Its context menu moves it under another agent or to the top level, and
 * when it is picked, every picked agent with it. */
export function WorkAgentRow({
	agentId,
	under,
	headingProject,
	spaceName,
	dayStart,
	selected = false,
	picks = NO_PICKS,
	pickedRun,
	variant = "list",
	onSelect,
	onMoved,
}: {
	agentId: string;
	under?: string;
	/** The project its section heading names, when the list is grouped by
	 * project. */
	headingProject?: string;
	spaceName: string | undefined;
	dayStart: number;
	selected?: boolean;
	/** The rows picked in its list; its menu acts on all of them when it is
	 * one of them. */
	picks?: ReadonlySet<string>;
	/** Where it sits among the picked rows next to it; absent unpicked. */
	pickedRun?: PickedRun;
	variant?: AgentListRowVariant;
	onSelect?: (key: string, event: MouseEvent) => void;
	/** After its menu moved agents. */
	onMoved?: () => void;
}) {
	const placement = useAgentAttentionPlacement(agentId, dayStart);
	const managerProject = useAgentProjectName(under);
	const projectNamedAbove = headingProject ?? managerProject;
	const facts = useAgentRowFacts(agentId, {
		...placement,
		...(spaceName ? { spaceName } : {}),
		...(under ? { below: under } : {}),
		...(projectNamedAbove ? { projectNamedAbove } : {}),
	});
	const moving = useMemo(
		() => [...rowPicksTargets(picks, agentId)],
		[picks, agentId],
	);
	if (!facts) return null;
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>
				<div className="rounded-md data-[state=open]:bg-glass-tint-hover">
					<AgentRow
						row={agentRowModel(facts)}
						variant={variant}
						selected={selected}
						picked={pickedRun}
						onSelect={onSelect}
					/>
				</div>
			</ContextMenuTrigger>
			<ContextMenuContent className="min-w-56 max-w-80">
				<AgentManagerMenuItems agentIds={moving} onMoved={onMoved} />
			</ContextMenuContent>
		</ContextMenu>
	);
}

/** A plain shell's row in the list, summing up the agents it started. */
function WorkShellRow({
	shell,
	selected,
	picked,
	onSelect,
}: {
	shell: WorkShellEntry;
	selected: boolean;
	picked: PickedRun | undefined;
	onSelect: (key: string, event: MouseEvent) => void;
}) {
	const managed = useAgentManagedSummary(shell.key);
	return (
		<AgentRow
			row={agentRowModel(workShellRowFacts(shell, managed))}
			selected={selected}
			picked={picked}
			onSelect={onSelect}
		/>
	);
}
