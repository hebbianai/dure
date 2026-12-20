import { useSurfaceCommit } from "@/components/common/usePageWork";
import {
	type CSSProperties,
	type KeyboardEvent,
	type MouseEvent,
	type ReactNode,
	memo,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
} from "react";
import { AgentManagerMenuItems } from "@/components/agents/AgentManagerMenu";
import {
	type AgentListRowVariant,
	AgentRow,
	type AgentRowManagedFold,
} from "@/components/agents/AgentRow";
import {
	useAgentManagedSummary,
	useAgentRelations,
} from "@/components/agents/useAgentRelations";
import {
	useAgentProjectName,
	useAgentRowFacts,
	useAgentRowTitles,
} from "@/components/agents/useAgentRowFacts";
import { useAgentAttentionPlacement } from "@/components/agents/useNextUp";
import { SectionHeaderRow } from "@/components/sidebar/SidebarItems";
import { useSidebarScrollMemory } from "@/components/sidebar/useSidebarScrollMemory";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { Segmented } from "@/components/ui/segmented";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { Disclosure } from "@/components/ui/disclosure";
import { useWorkStarts } from "@/components/work/useWorkStarts";
import {
	useWorkView,
	type WorkShellEntry,
	type WorkView,
	workShellRowFacts,
} from "@/components/work/useWorkView";
import { WorkStarts } from "@/components/work/WorkStarts";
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
import {
	focusWorkListRow,
	WORK_LIST_LEVEL_ATTRIBUTE,
	workListManagerRowKey,
	workListRowKey,
} from "@/lib/work/workListFocus";
import {
	type WorkDepth,
	type WorkListBranch,
	type WorkListFold,
	type WorkListFoldAnchor,
	type WorkListFoldKind,
	type WorkListRow,
	workBranchLines,
	workFoldRowCount,
	workListDrawnRows,
	workListFoldKeys,
	workListManagers,
	workRowOpen,
} from "@/lib/work/workViewList";
import { useWorkViewStore } from "@/lib/work/workViewStore";

/** How far one level of nesting indents a row under its manager, and a
 * fold under the manager that holds it. */
const LEVEL_INDENT_PX = 12;

/** A row's line: its level, for whoever reads the list (workListLevel), and
 * its indent. */
function rowLineProps(level: number) {
	return {
		[WORK_LIST_LEVEL_ATTRIBUTE]: level,
		style: level > 0 ? { paddingLeft: level * LEVEL_INDENT_PX } : undefined,
	};
}

/** A fold's line: its level, and its indent for its summary alone
 * (FOLD_SUMMARY_INDENT). Its rows stand at the same level and indent their
 * own lines, so the fold's own line takes none. */
function foldLineProps(level: number) {
	return {
		[WORK_LIST_LEVEL_ATTRIBUTE]: level,
		style: { "--work-fold-indent": `${level * LEVEL_INDENT_PX}px` } as CSSProperties,
	};
}

/** A fold summary's start padding: its own 6px, and its line's indent. */
const FOLD_SUMMARY_INDENT =
	"ps-[calc(0.375rem_+_var(--work-fold-indent,0px))] pe-1.5";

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
 * what needs a person at any depth with its path, each group's trees with
 * their idle and ended agents folded, and today's results, folded. A row
 * that manages agents opens to them by its chevron, or by Right and Left
 * while it is selected or focused. Selecting a row only changes the
 * selection: it mounts no terminal, opens no pane and acknowledges nothing.
 * Cmd/Ctrl- and Shift-click pick rows to move together, and Esc lets them go.
 * While the pointer or focus is in the list its arrangement holds still; what
 * the person opens or closes shows at once. */
export function WorkList({ className }: { className?: string }) {
	const view = useWorkView();
	return <WorkListContent view={view} className={className} />;
}

// The view describes the arrangement. Individual rows subscribe to their
// own changing prompts, runtime and attention even when it stays the same.
const WorkListContent = memo(function WorkListContent({
	view,
	className,
}: {
	view: WorkView;
	className?: string;
}) {
	useSurfaceCommit("commit.workView");
	const { value: list, region, presence } = useHeldWhilePresent(view.list);
	const selected = useWorkViewStore((state) => state.selected);
	const picks = useWorkViewStore((state) => state.picks);
	const select = useWorkViewStore((state) => state.select);
	const clickRow = useWorkViewStore((state) => state.click);
	const keepPicksWithin = useWorkViewStore((state) => state.keepPicksWithin);
	const clearPicks = useWorkViewStore((state) => state.clearPicks);
	const openFolds = useWorkViewStore((state) => state.openFolds);
	const managerRowsOpen = useWorkViewStore((state) => state.managerRowsOpen);
	const setManagerRowOpen = useWorkViewStore((state) => state.setManagerRowOpen);
	const grouping = useWorkViewStore((state) => state.grouping);
	const scroller = useRef<HTMLDivElement>(null);
	const root = useRef<HTMLDivElement>(null);
	const empty = list.groups.length === 0;
	const starts = useWorkStarts();
	// Closing the side panel closes the list, and opening it brings the list
	// back where it was scrolled; a grouping is its own list, as in Spaces.
	useSidebarScrollMemory(root, `work:${grouping}`, !empty);
	const listed = useMemo<WorkListListed>(
		() => ({ folds: workListFoldKeys(list), managers: workListManagers(list) }),
		[list],
	);
	// The rows on screen as drawn, a row shown twice at each place, and each
	// row once for keyboard movement.
	const drawnRows = useMemo(
		() => workListDrawnRows(list, { folds: openFolds, managers: managerRowsOpen }),
		[list, openFolds, managerRowsOpen],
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
	const lines = (branch: WorkListBranch, headingProject?: string) => (
		<WorkLines
			branch={branch}
			view={view}
			selection={selection}
			listed={listed}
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
		// Right opens a lead's row and Left closes it, as a tree's do: the
		// focused one where it stands in its tree, or the selected one while
		// the list itself has focus.
		if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
			const key =
				event.target === event.currentTarget
					? selected
					: workListManagerRowKey(event.target);
			const manager = key == null ? undefined : listed.managers.get(key);
			if (!manager) return;
			const open = event.key === "ArrowRight";
			event.preventDefault();
			if (workRowOpen(manager, managerRowsOpen) !== open) {
				setManagerRowOpen(manager.key, open, listed.managers);
			}
			return;
		}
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
			ref={root}
			data-slot="work-list"
			className={cn("flex min-h-0 min-w-0 flex-col", className)}
		>
			<SectionHeaderRow
				as="h2"
				className="shrink-0"
				label={t("work.title")}
			/>
			<WorkListOptions />
			<WorkStarts starts={starts} />
			{empty ? (
				starts.length === 0 && (
					<p className="px-3 py-2 text-meta text-muted-foreground">
						{t("work.list.empty")}
					</p>
				)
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
								{lines({ rows: list.needsYou, folds: [] })}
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
									hint={group.projectHint}
								>
									{lines(group, project)}
								</WorkSection>
							);
						})}
						{lines({ rows: [], folds: [list.resultsToday] })}
					</div>
				</SidebarScrollArea>
			)}
		</div>
	);
});

function WorkListOptions() {
	const depth = useWorkViewStore((state) => state.depth);
	const setDepth = useWorkViewStore((state) => state.setDepth);
	const grouping = useWorkViewStore((state) => state.grouping);
	const setGrouping = useWorkViewStore((state) => state.setGrouping);
	return (
		// The controls keep their natural width, starting where the rows do,
		// in the side panel and in the main area's wider list alike; a narrow
		// panel shrinks the depth control.
		<div className="flex shrink-0 items-center gap-2 px-3 pt-1 pb-2">
			<Segmented<WorkDepth>
				variant="pills"
				size="sm"
				className="min-w-0"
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
	hint,
	children,
}: {
	/** Absent for the one list shown without grouping. */
	heading: string | undefined;
	/** What tells this heading from another of the same name. */
	hint?: string;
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
					className="flex h-7 items-center gap-1 px-2 text-meta font-medium text-muted-foreground"
				>
					{heading}{" "}
					{hint && (
						<span className="min-w-0 truncate font-normal text-muted-foreground/70">
							· {hint}
						</span>
					)}
				</h3>
			)}
			{children}
		</section>
	);
}

/** A folded part of the list, labelled with how many rows it shows, open
 * while the person keeps it open. Its summary stands as tall as a section
 * heading, its chevron on the rows' dot column and its label on their title
 * column; the rows it reveals line up with the rows above. Beyond the indent
 * cap it names its managers first, as a capped row's path does. */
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
	const managerRowsOpen = useWorkViewStore((state) => state.managerRowsOpen);
	const look = FOLD_LOOK[fold.kind];
	const label = `${t(look.labelKey)} · ${workFoldRowCount(fold, managerRowsOpen)}`;
	return (
		<Disclosure
			size="meta"
			summaryClassName={cn(
				"h-7",
				FOLD_SUMMARY_INDENT,
				look.quiet && "text-muted-foreground hover:text-foreground",
			)}
			bodyClassName="mt-0 pl-0"
			open={open}
			onOpenChange={(next) => setFoldOpen(fold.key, next, listFolds)}
			label={
				fold.anchor ? (
					<AnchoredFoldLabel anchor={fold.anchor} label={label} />
				) : (
					label
				)
			}
		>
			{children}
		</Disclosure>
	);
}

/** A fold's label after the managers it stands under, from its anchor down:
 * the names may be cut, the label never. */
function AnchoredFoldLabel({
	anchor,
	label,
}: {
	anchor: WorkListFoldAnchor;
	label: string;
}) {
	const relations = useAgentRelations();
	const keys = useMemo(
		() => [...relations.chain(anchor.manager, anchor.under), anchor.manager],
		[relations, anchor],
	);
	const names = useAgentRowTitles(keys).filter((title) => title !== undefined);
	return (
		<span className="flex min-w-0 items-center">
			<span className="min-w-0 truncate">{names.join(" › ")}</span>
			<span className="shrink-0 whitespace-pre">{` · ${label}`}</span>
		</span>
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

/** Every fold and managing row the list has now: what is open is kept for
 * these, and a choice saved for anything else is dropped. */
interface WorkListListed {
	readonly folds: readonly string[];
	readonly managers: ReadonlyMap<string, WorkListRow>;
}

/** A branch's lines in reading order (workBranchLines): its rows, each open
 * one followed by what it manages, then its folds, each holding its own
 * lines. Absent when there are none. */
function WorkLines({
	branch,
	view,
	selection,
	listed,
	headingProject,
}: {
	branch: WorkListBranch;
	view: WorkView;
	selection: WorkRowSelection;
	listed: WorkListListed;
	/** The project the rows' section heading names, if it names one. */
	headingProject?: string;
}) {
	const managerRowsOpen = useWorkViewStore((state) => state.managerRowsOpen);
	const setManagerRowOpen = useWorkViewStore((state) => state.setManagerRowOpen);
	const lines = useMemo(
		() => workBranchLines(branch, managerRowsOpen),
		[branch, managerRowsOpen],
	);
	if (lines.length === 0) return null;
	// The rows of one list follow each other: adjacent picks at one level are
	// one surface; a fold between them ends the run.
	const runs = pickedRuns(
		lines.map((line) => (line.kind === "row" ? line.row : null)),
		selection.picked,
	);
	return (
		<ul>
			{lines.map((line) =>
				line.kind === "row" ? (
					<WorkRow
						key={`row:${line.row.key}`}
						row={line.row}
						view={view}
						selection={selection}
						pickedRun={runs.get(line.row.key)}
						headingProject={headingProject}
						managedFold={
							line.row.managed && {
								open: line.open,
								onOpenChange: (open) =>
									setManagerRowOpen(line.row.key, open, listed.managers),
							}
						}
					/>
				) : (
					<li key={`fold:${line.fold.key}`} {...foldLineProps(line.fold.level)}>
						<WorkFold fold={line.fold} listFolds={listed.folds}>
							<WorkLines
								branch={{ rows: line.fold.rows, folds: [] }}
								view={view}
								selection={selection}
								listed={listed}
								headingProject={headingProject}
							/>
						</WorkFold>
					</li>
				),
			)}
		</ul>
	);
}

function WorkRow({
	row,
	view,
	selection,
	pickedRun,
	headingProject,
	managedFold,
}: {
	row: WorkListRow;
	view: WorkView;
	selection: WorkRowSelection;
	pickedRun: PickedRun | undefined;
	headingProject: string | undefined;
	managedFold: AgentRowManagedFold | undefined;
}) {
	const shell = view.shells.get(row.key);
	const selected = selection.selected === row.key;
	// This copy of the row: a row drawn twice ranges from where it was clicked.
	const onSelect = (_key: string, event: MouseEvent) =>
		selection.onClick(row, event);
	return (
		<li {...rowLineProps(row.level)}>
			{shell ? (
				<WorkShellRow
					shell={shell}
					selected={selected}
					picked={pickedRun}
					managedFold={managedFold}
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
					managedFold={managedFold}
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
 * manager (an open row in the list, or a detail's managed list) the
 * indentation or the list shows the path, so the row names only the managers
 * below that one,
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
	managedFold,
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
	/** Its chevron, in a list that opens a row to what it manages. */
	managedFold?: AgentRowManagedFold;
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
						managedFold={managedFold}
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
	managedFold,
	onSelect,
}: {
	shell: WorkShellEntry;
	selected: boolean;
	picked: PickedRun | undefined;
	managedFold: AgentRowManagedFold | undefined;
	onSelect: (key: string, event: MouseEvent) => void;
}) {
	const managed = useAgentManagedSummary(shell.key);
	return (
		<AgentRow
			row={agentRowModel(workShellRowFacts(shell, managed))}
			selected={selected}
			picked={picked}
			managedFold={managedFold}
			onSelect={onSelect}
		/>
	);
}
