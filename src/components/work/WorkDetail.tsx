import {
	ChevronLeft,
	ChevronRight,
	CircleArrowUp,
	Expand,
	LayoutGrid,
	type LucideIcon,
	PencilLine,
	Pin,
	X,
} from "lucide-react";
import {
	type KeyboardEvent,
	type ReactNode,
	useCallback,
	useMemo,
	useState,
} from "react";
import { flushSync } from "react-dom";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { AgentNameEdit } from "@/components/agents/AgentNameEdit";
import { AgentRow } from "@/components/agents/AgentRow";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentDisplayState } from "@/components/agents/useAgentDisplayState";
import {
	useAgentRegistryHydrated,
	useIndexedAgent,
} from "@/components/agents/useAgentIndex";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useAgentRowFacts } from "@/components/agents/useAgentRowFacts";
import { useOlderAgents } from "@/components/agents/useAgentUpdate";
import {
	useAgentAttentionPlacement,
	useAgentRevealSpaceNames,
	useAgentRevealTargets,
} from "@/components/agents/useNextUp";
import { useEditFromMenu } from "@/components/common/InlineNameEdit";
import { useFollowConversationInWork } from "@/components/sessions/useFollowConversation";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { IconButton } from "@/components/ui/icon-button";
import { WorkBackgroundWork } from "@/components/work/WorkBackgroundWork";
import { WorkAlsoManagedBy, WorkBreadcrumb } from "@/components/work/WorkBreadcrumb";
import { WorkConversation } from "@/components/work/WorkConversation";
import { WorkManagedList } from "@/components/work/WorkManagedList";
import {
	useWorkShell,
	workShellRowFacts,
	type WorkShellEntry,
} from "@/components/work/useWorkView";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { type AgentRowModel, agentRowModel } from "@/lib/agents/agentRowModel";
import { openAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { cn } from "@/lib/utils";
import { focusWorkListRow, workListIn } from "@/lib/work/workListFocus";
import {
	type WorkColumnActionKind,
	type WorkDetailColumn as WorkDetailColumnPlace,
	workColumnActions,
} from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import {
	isMainWindow,
	openAgentSessionWindow,
} from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One detail column: an agent with the agents above it, the other agents
 * that manage it, the agents it manages, the work it runs in its own session
 * and its conversation with a composer. Every column is this same view, the
 * selection's and each pinned one's. Selecting any agent in it drills in by
 * selecting that agent. The controls at its card's trailing edge end with
 * the one that closes it, and an Esc that nothing inside it claimed closes
 * it the same way. */
export function WorkDetailColumn({
	column,
	alone,
	dayStart,
}: {
	column: WorkDetailColumnPlace;
	/** The only column shown: it needs no mark for being selected. */
	alone: boolean;
	/** Start of the local day: the Work view's result window. */
	dayStart: number;
}) {
	const marked = column.selected && !alone;
	const close = useCloseWorkColumn();
	// A composer, a menu or a terminal keeps its own Esc (isUnclaimedEscape).
	// The native event carries isComposing, which React's does not.
	const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
		if (!isUnclaimedEscape(event.nativeEvent)) return;
		event.preventDefault();
		close(column.key, event.currentTarget);
	};
	return (
		// Focusable from a click anywhere in it, so its Esc reaches it.
		<div
			data-slot="work-column"
			data-work-column={column.key}
			aria-current={marked ? "true" : undefined}
			tabIndex={-1}
			className={cn(
				"flex h-full min-w-[22rem] flex-1 flex-col overflow-hidden border-glass-hairline outline-none not-first:border-l",
				marked && "bg-glass-tint",
			)}
			onKeyDown={onKeyDown}
		>
			{column.kind === "shell" ? (
				<WorkShellColumn column={column} dayStart={dayStart} />
			) : (
				<WorkAgentColumn
					agentId={column.key}
					column={column}
					dayStart={dayStart}
				/>
			)}
		</div>
	);
}

function WorkAgentColumn({
	agentId,
	column,
	dayStart,
}: {
	agentId: string;
	column: WorkDetailColumnPlace;
	dayStart: number;
}) {
	const agent = useIndexedAgent(agentId);
	const hydrated = useAgentRegistryHydrated();
	if (agent) {
		return (
			<WorkAgentDetail agent={agent} column={column} dayStart={dayStart} />
		);
	}
	if (!hydrated) return null;
	// A pin outlives its agent until the person closes it: it never
	// disappears on its own.
	return (
		<WorkColumnNotice column={column} message={t("work.detail.removed")} />
	);
}

/** An SSH agent signs in on its host from a terminal in its pane's dock,
 * which the Work detail has none of; its pane's toolbar offers the switch. */
function signsInOnItsHost(agent: Agent): boolean {
	return (
		isHmuxPaneBinding(agent.runtimeBinding) &&
		agent.runtimeBinding.source === "ssh"
	);
}

/** The account control the agent's pane offers, shown while the agent is
 * signed out: a switch moves its conversation to a signed-in account, the
 * other way out besides signing in again in its terminal. It stays mounted,
 * and whenever the pane's toolbar must show it (`mustShow`: a pending switch,
 * a failure or an open menu) it shows here too, signed in or not. So a
 * sign-in in the terminal does not cut a switch off mid-flow, and a switch
 * started from the pane reads the same here. */
function WorkAccountSwitch({
	agent,
	signedOut,
}: {
	agent: Agent;
	signedOut: boolean;
}) {
	const [transitioning, setTransitioning] = useState(false);
	const [menuOpen, setMenuOpen] = useState(false);
	const port = useMemo(
		() => ({
			...agentCredentialPort(agent.id),
			menu: { open: menuOpen, onOpenChange: setMenuOpen },
		}),
		[agent.id, menuOpen],
	);
	const account = useAgentAccountSwitch({
		agent,
		binding: isHmuxPaneBinding(agent.runtimeBinding)
			? agent.runtimeBinding
			: undefined,
		port,
		transitioning,
		setTransitioning,
	});
	if (!account.switcher) return null;
	return (
		<>
			{(signedOut || account.mustShow) && (
				<AgentCredentialSwitcher {...account.switcher} />
			)}
			{account.dialog}
		</>
	);
}

/** Keeps the column on the agent's conversation when another agent goes on
 * with it. One per agent: what happened before the column opened stays. */
function WorkConversationFollow({ agent }: { agent: Agent }) {
	useFollowConversationInWork(agent);
	return null;
}

function WorkAgentDetail({
	agent,
	column,
	dayStart,
}: {
	agent: Agent;
	column: WorkDetailColumnPlace;
	dayStart: number;
}) {
	const select = useWorkViewStore((state) => state.select);
	const selected = useWorkViewStore((state) => state.selected);
	const relations = useAgentRelations();
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const target = useAgentRevealTargets(agentIds).get(agent.id);
	const launchPaneId = useAgentLaunchPaneId(
		agent.id,
		target?.kind === "pane" ? target.panelId : undefined,
	);
	const spaceName = useAgentRevealSpaceNames(agentIds, "pane").get(agent.id);
	const placement = useAgentAttentionPlacement(agent.id, dayStart);
	const { state } = useAgentDisplayState(agent);
	// "Update agents" runs in the main window, and opens its list there.
	const older = useOlderAgents();
	const updatable =
		isMainWindow() && older.some((entry) => entry.agentId === agent.id);
	const manager = relations.managerOf(agent.id);
	// The breadcrumb names the agents above, so the row itself names none.
	const facts = useAgentRowFacts(agent.id, {
		...placement,
		...(agent.branch ? { branch: agent.branch } : {}),
		...(spaceName ? { spaceName } : {}),
		...(manager ? { below: manager } : {}),
	});
	if (!facts) return null;
	// The managed fold below sums up what it manages, so the card does not.
	const { managed: _summedUpBelow, ...cardFacts } = facts;
	// The large window takes over the pane it was opened for, so it gets the
	// pane's owner id when the agent has one.
	const pane = target?.kind === "pane" ? target : undefined;
	const paneOwnerId = pane ? `${pane.desktopId}:${pane.panelId}` : undefined;
	const openLargeWindow = agentSessionWindowTarget(agent)
		? () => void openAgentSessionWindow(agent.id, facts.title, paneOwnerId)
		: undefined;
	return (
		<section aria-label={facts.title} className="flex min-h-0 flex-1 flex-col">
			<WorkConversationFollow key={agent.id} agent={agent} />
			<header className="flex shrink-0 flex-col gap-1.5 p-3">
				<WorkBreadcrumb agentId={agent.id} onSelect={select} />
				<WorkAgentCard
					row={agentRowModel(cardFacts)}
					actions={
						<WorkDetailActions
							column={column}
							account={
								!signsInOnItsHost(agent) && (
									<WorkAccountSwitch
										agent={agent}
										signedOut={state === "signedOut"}
									/>
								)
							}
							actions={[
								...(openLargeWindow
									? [
											{
												icon: Expand,
												labelKey: "terminal.largeView.open",
												run: openLargeWindow,
											},
										]
									: []),
								{
									icon: LayoutGrid,
									labelKey: "work.detail.showInSpace",
									run: () => revealAgent(agent.id),
								},
								...(updatable
									? [
											{
												icon: CircleArrowUp,
												labelKey: "agents.update.open",
												run: openAgentUpdate,
											},
										]
									: []),
							]}
						/>
					}
				/>
				<WorkAlsoManagedBy agentId={agent.id} onSelect={select} />
			</header>
			<WorkDetailBody className={CONVERSATION_ROOM}>
				<WorkManagedList
					agentId={agent.id}
					dayStart={dayStart}
					selected={selected}
					onSelect={select}
				/>
				<WorkBackgroundWork agent={agent} />
				<WorkConversation
					agent={agent}
					paneId={pane?.panelId}
					launchPaneId={launchPaneId}
					onOpenLargeWindow={openLargeWindow}
				/>
			</WorkDetailBody>
		</section>
	);
}

/** The agent's pane whose launch pills its composer offers: the pane its
 * detail reveals, else one of its panes that is no pane to reveal, which is a
 * hidden one: hidden in place, it stays mounted and keeps publishing them.
 * Read from what each pane shows, so a pane since given to another agent is
 * never taken for this one's. */
function useAgentLaunchPaneId(
	agentId: string,
	revealed: string | undefined,
): string | undefined {
	const layouts = useStore((state) => state.layouts);
	const spaces = useStore((state) => state.spaces);
	return useMemo(() => {
		if (revealed) return revealed;
		const spaceIds = new Set(spaces.map((space) => space.id));
		return agentPaneLocations(layouts, mountedDockviewEntries()).find(
			(pane) => pane.agentId === agentId && spaceIds.has(pane.desktopId),
		)?.panelId;
	}, [agentId, revealed, layouts, spaces]);
}

/** An agent's card at the top of its detail. The card names the agent, so
 * its name renames it in place (AgentNameEdit), and so does the card's
 * menu's Rename…. */
function WorkAgentCard({
	row,
	actions,
}: {
	row: AgentRowModel;
	actions: ReactNode;
}) {
	const [renaming, setRenaming] = useState(false);
	const renameFromMenu = useEditFromMenu(() => setRenaming(true));
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>
				<div data-slot="work-agent-card" className="min-w-0">
					<AgentRow
						row={row}
						variant="card"
						name={
							<AgentNameEdit
								agentId={row.agentId}
								title={row.title}
								editing={renaming}
								onEditingChange={setRenaming}
							/>
						}
						actions={actions}
					/>
				</div>
			</ContextMenuTrigger>
			<ContextMenuContent {...renameFromMenu.content}>
				<ContextMenuItem {...renameFromMenu.item}>
					<PencilLine />
					{t("common.agentRename.menu")}
				</ContextMenuItem>
			</ContextMenuContent>
		</ContextMenu>
	);
}

/** The room below a detail's header, shared by the agents it manages and
 * what stands below them. A size container: the managed rows take their own
 * height up to this room, less their fold line and the room that what
 * stands below keeps (`--work-below-managed`, read by WorkManagedList). */
function WorkDetailBody({
	className,
	children,
}: {
	className?: string;
	children: ReactNode;
}) {
	return (
		<div
			className={cn(
				"flex min-h-0 flex-1 flex-col [container-type:size]",
				className,
			)}
		>
			{children}
		</div>
	);
}

/** What an agent's conversation keeps of its detail's body below the
 * managed rows: three fifths while it shows a conversation, so the fold
 * line and rows take at most two fifths, and only the lines of its note
 * (WorkConversation's `work-no-conversation`, its large-window button and a
 * signed-out line) while it has none to show. */
const CONVERSATION_ROOM =
	"[--work-below-managed:60cqh] has-[[data-slot=work-no-conversation]]:[--work-below-managed:8rem]";

/** One of a detail's own controls: the way to its large window or Space. */
interface WorkDetailAction {
	readonly icon: LucideIcon;
	readonly labelKey: string;
	readonly run: () => void;
}

/** A detail's controls at its card's trailing edge: its own first, then its
 * account control when it shows (`WorkAccountSwitch`), then its column's,
 * ending with the one that closes it. Icons with tooltips and accessible
 * names, so the header spends no line on them. */
function WorkDetailActions({
	column,
	actions,
	account,
}: {
	column: WorkDetailColumnPlace;
	actions: readonly WorkDetailAction[];
	account?: ReactNode;
}) {
	return (
		<>
			{actions.map(({ icon: Icon, labelKey, run }) => (
				<IconButton key={labelKey} title={t(labelKey)} onClick={run}>
					<Icon />
				</IconButton>
			))}
			{account}
			<WorkColumnActions column={column} className="ms-1.5" />
		</>
	);
}

/** What each column control shows and does. A pinned column closes by
 * unpinning, and says so. */
const COLUMN_ACTIONS: Readonly<
	Record<
		WorkColumnActionKind,
		{
			readonly icon: LucideIcon;
			readonly labelKey: string;
			readonly run: (key: string, close: () => void) => void;
		}
	>
> = {
	moveLeft: {
		icon: ChevronLeft,
		labelKey: "work.detail.moveLeft",
		run: (key) => useWorkViewStore.getState().movePin(key, -1),
	},
	moveRight: {
		icon: ChevronRight,
		labelKey: "work.detail.moveRight",
		run: (key) => useWorkViewStore.getState().movePin(key, 1),
	},
	pin: {
		icon: Pin,
		labelKey: "work.detail.pin",
		run: (key) => useWorkViewStore.getState().pin(key),
	},
	unpin: {
		icon: X,
		labelKey: "work.detail.unpin",
		run: (_, close) => close(),
	},
	close: { icon: X, labelKey: "common.close", run: (_, close) => close() },
};

/** A column's controls, ending with the one that closes it
 * (workColumnActions). */
function WorkColumnActions({
	column,
	className,
}: {
	column: WorkDetailColumnPlace;
	className?: string;
}) {
	const pinned = useWorkViewStore((state) => state.pinned);
	const close = useCloseWorkColumn();
	return (
		<span
			data-slot="work-column-actions"
			className={cn("flex items-center gap-0.5", className)}
		>
			{workColumnActions(column, pinned).map(({ kind, disabled }) => {
				const { icon: Icon, labelKey, run } = COLUMN_ACTIONS[kind];
				return (
					<IconButton
						key={kind}
						title={t(labelKey)}
						disabled={disabled}
						onClick={(event) => {
							const from = event.currentTarget;
							run(column.key, () => close(column.key, from));
						}}
					>
						<Icon />
					</IconButton>
				);
			})}
		</span>
	);
}

/** Close a column (the store's closeColumn) and hand focus back to the Work
 * list: to the closed entry's row (or the closed fold that holds it), or to
 * its nearest manager's while the list leaves it out at this depth, so focus
 * does not drop with the column. With the side panel closed there is no list
 * while other columns stand, and focus goes to the one beside it. */
function useCloseWorkColumn(): (key: string, from: Element) => void {
	const relations = useAgentRelations();
	return useCallback(
		(key, from) => {
			const closing = from.closest('[data-slot="work-column"]');
			const beside =
				closing?.nextElementSibling ?? closing?.previousElementSibling;
			// Closing the last column with the side panel closed brings the list
			// into the main area (WorkMain), which has to stand before it takes
			// focus.
			flushSync(() => useWorkViewStore.getState().closeColumn(key));
			// The chain runs from the root down.
			const listed = focusWorkListRow(workListIn(from.ownerDocument), [
				key,
				...[...relations.chain(key)].reverse(),
			]);
			if (!listed && beside instanceof HTMLElement && beside.isConnected) {
				beside.focus();
			}
		},
		[relations],
	);
}

/** A column with nothing to show but a note, under its controls. */
function WorkColumnNotice({
	column,
	message,
}: {
	column: WorkDetailColumnPlace;
	message: string;
}) {
	return (
		<>
			{/* Where a card's controls stand in the columns beside it: the
			    header's 12px inset, then the card's own (AgentRow). */}
			<div className="flex shrink-0 justify-end p-3">
				<div className="pe-2 pt-2.5">
					<WorkColumnActions column={column} />
				</div>
			</div>
			<p className="m-auto max-w-72 p-4 text-center text-xs text-muted-foreground">
				{message}
			</p>
		</>
	);
}

/** A plain shell pane: its card, the way to its pane and the agents started
 * from it. It has no Agent record, so no conversation or pin. */
function WorkShellColumn({
	column,
	dayStart,
}: {
	column: WorkDetailColumnPlace;
	dayStart: number;
}) {
	const shell = useWorkShell(column.key);
	if (!shell) {
		return <WorkColumnNotice column={column} message={t("work.detail.empty")} />;
	}
	return <WorkShellDetail shell={shell} column={column} dayStart={dayStart} />;
}

function WorkShellDetail({
	shell,
	column,
	dayStart,
}: {
	shell: WorkShellEntry;
	column: WorkDetailColumnPlace;
	dayStart: number;
}) {
	const select = useWorkViewStore((state) => state.select);
	const selected = useWorkViewStore((state) => state.selected);
	// The managed fold below sums up what it manages, so the card does not.
	const cardFacts = workShellRowFacts(shell);
	return (
		<section aria-label={shell.title} className="flex min-h-0 flex-1 flex-col">
			<header className="flex shrink-0 flex-col p-3">
				<AgentRow
					row={agentRowModel(cardFacts)}
					variant="card"
					actions={
						<WorkDetailActions
							column={column}
							actions={[
								{
									icon: LayoutGrid,
									labelKey: "work.detail.showInSpace",
									run: () => navigateToPanel(shell.desktopId, shell.panelId),
								},
							]}
						/>
					}
				/>
			</header>
			{/* Nothing stands below the agents it started, so their rows take
			    the whole body. */}
			<WorkDetailBody>
				<WorkManagedList
					agentId={shell.key}
					dayStart={dayStart}
					selected={selected}
					onSelect={select}
				/>
			</WorkDetailBody>
		</section>
	);
}

export function WorkDetailEmpty() {
	return (
		<p className="m-auto max-w-72 text-center text-xs text-muted-foreground">
			{t("work.detail.empty")}
		</p>
	);
}
