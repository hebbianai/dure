import { ArrowDown, ArrowUp, Bell, BellOff, ChevronDown, Columns2, Copy, Eye, EyeOff, Info, LayoutGrid, type LucideIcon, Mail, MailOpen, Pin, PinOff, Play, RotateCw, SquareArrowOutUpRight, SquareChevronRight, SquareTerminal, Trash2, UserPlus } from "lucide-react";
import { Fragment, type ReactNode, useContext, useState } from "react";
import { JoinedChannels } from "@/components/team/TeamClientSource";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import {
	AgentContextMenu,
	type AgentContextMenuStandardSlots,
} from "@/components/agents/AgentContextMenu";
import { AgentFollowChecksItem } from "@/components/agents/AgentFollowChecksItem";
import { AgentKeepAwakeItem } from "@/components/agents/AgentKeepAwakeItem";
import { AgentManagerMenuItems } from "@/components/agents/AgentManagerMenu";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuSeparator,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { setWorkRowPinned, type WorkRow, useRowName, workRowKeyOf } from "@/components/work/useWorkConversations";
import { WorkSectionDialog, WorkSectionMenu } from "@/components/work/WorkSectionMenu";
import { useWorkConversationHistory } from "@/components/work/useWorkConversationHistory";
import { WorkGoOnWithItem } from "@/components/work/WorkGoOnWithItem";
import { WorkTitleAgentItems } from "@/components/work/WorkTitleAgentItems";
import { useAgentNotificationsMute } from "@/lib/agents/agentNotificationMute";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { agentSourcePaneOwnerId } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { showErrorToast } from "@/lib/toast";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { partyAgentId } from "@/lib/work/conversationList";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useFailedStart, useFailedStarts } from "@/lib/work/failedStartStore";
import { hasRoomBeside } from "@/lib/work/openConversations";
import { openWorkRowBeside } from "@/lib/work/openWorkRowBeside";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { changeWorkRow } from "@/lib/work/workListActions";
import { type WorkRowMenuAction, type WorkRowMenuEntry, workRowMenuEntries } from "@/lib/work/workRowMenu";
import { noChoices, rowChoices, type WorkListChange, type WorkListChoices } from "@/lib/work/workSections";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

const ICONS: Readonly<Record<WorkRowMenuAction, LucideIcon>> = {
	resume: Play,
	retryStart: RotateCw,
	removeStart: Trash2,
	pin: Pin,
	unpin: PinOff,
	movePinUp: ArrowUp,
	movePinDown: ArrowDown,
	copySessionId: Copy,
	copyAgentId: Copy,
	openBeside: Columns2,
	mute: BellOff,
	unmute: Bell,
	read: MailOpen,
	unread: Mail,
	openWindow: SquareArrowOutUpRight,
	copy: Copy,
	hide: EyeOff,
	restore: Eye,
	delete: Trash2,
};

interface WorkTitleActions {
	onOpenAbout?: () => void;
	onOpenPane?: () => void;
	onOpenTerminal?: () => void;
	onOpenShell?: () => void;
}

/** The title is a button only when the app owns the agent's actions. */
export function WorkConversationTitle({ row, name, ...actions }: { row: WorkRow; name: string } & WorkTitleActions) {
	return (
		<h1 className="m-0 min-w-0 truncate text-xs font-medium text-foreground">
			{row.agent ? (
				<AgentTitle key={row.agent.app.id} row={row} agent={row.agent.app} name={name} {...actions} />
			) : <span className="pl-2">{name}</span>}
		</h1>
	);
}

function AgentTitle({ row, agent, name, ...actions }: { row: WorkRow; agent: Agent; name: string } & WorkTitleActions) {
	// Here, not in the menu: a chosen conversation opens after the menu closed.
	const history = useWorkConversationHistory(agent, row.key);
	return (
		<WorkRowMenu
			row={row}
			title={name}
			agentItems={<WorkTitleAgentItems agent={agent} history={history} />}
			{...actions}
		>
			<button
				type="button"
				className="flex h-7 max-w-full items-center gap-1.5 rounded-full px-2 hover:bg-glass-tint-hover focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring data-[state=open]:bg-glass-tint-selected"
			>
				<ProviderGlyph provider={agent.provider} className="size-3.5" />
				<span className="truncate">{name}</span>
				<ChevronDown aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
			</button>
		</WorkRowMenu>
	);
}

export interface WorkRowPinMove {
	readonly up: boolean;
	readonly down: boolean;
	moveUp(): void;
	moveDown(): void;
}

type WorkRowMenuPlace =
	| ({
			title: string;
			/** What the agent's pane has in its toolbar. */
			agentItems: ReactNode;
	  } & WorkTitleActions)
	| {
			choices: WorkListChoices;
			names: readonly string[];
			shortId(id: string): string;
			/** The row's Start or Resume, while its agent isn't running. */
			resume?: { run(): void; label: string };
			/** Reorder actions while the row stands in the Pinned group. */
			pinMove?: WorkRowPinMove;
	  };

type WorkRowMenuProps = { row: WorkRow; children: ReactNode } & WorkRowMenuPlace;

function moveWorkRow(row: WorkRow, sectionName: string): void {
	const action: WorkListChange = sectionName
		? { operation: "move", section: sectionName }
		: { operation: "ungroup" };
	void changeWorkRow(row, action).catch(() =>
		showErrorToast(t("work.row.saveFailed")),
	);
}

/** Mounted only while the menu is open so closed sidebar rows pay no store
 * subscriptions or submenu renders. */
function WorkRowMenuBody({
	row,
	place,
	slots,
	onCreateSection,
}: {
	row: WorkRow;
	place: WorkRowMenuPlace;
	slots?: AgentContextMenuStandardSlots;
	onCreateSection: () => void;
}) {
	const dropdown = "title" in place;
	const inviteAgent = useContext(JoinedChannels) && row.direct?.source.profile === LOCAL_BACKEND_PROFILE &&
		row.agent?.profile === LOCAL_BACKEND_PROFILE && liveDirectAgentId(row.direct) === row.agent.app.id;
	const Item = dropdown ? DropdownMenuItem : ContextMenuItem;
	const agent = row.agent?.app;
	const sessionId = agent?.sessionId;
	const agentId = agent?.id ?? row.child?.agentId ?? (row.direct?.kind === "dm" ? partyAgentId(row.direct) : undefined);
	const name = useRowName(row);
	const title = dropdown ? place.title : name;
	const choices = dropdown ? noChoices : place.choices;
	const { section, hidden, canHide, markedUnread } = rowChoices(row, choices);
	const change = (action: WorkListChange) => {
		void changeWorkRow(row, action).catch(() => showErrorToast(t("work.row.saveFailed")));
	};
	const move = (sectionName: string) => moveWorkRow(row, sectionName);
	const notifications = useAgentNotificationsMute(agent?.id);
	const select = useWorkConversationStore((state) => state.select);
	const roomBeside = useWorkConversationStore((state) => hasRoomBeside(state, row.key, state.room));
	const failedStart = useFailedStart(row);
	const moveUpHint = formatShortcutLabels(useShortcutKeys("move-pinned-up"));
	const moveDownHint = formatShortcutLabels(useShortcutKeys("move-pinned-down"));
	const run: Readonly<Record<WorkRowMenuAction, () => void>> = {
		resume: () => {
			if (!dropdown) place.resume?.run();
		},
		retryStart: () => {
			if (row.direct) void useFailedStarts.getState().retry(row.key, row.direct.source.profile);
		},
		// The conversation asks first, over its box.
		removeStart: () => {
			useWorkNewStore.getState().close();
			select(row.key);
			useFailedStarts.getState().ask(row.key);
		},
		pin: () => setWorkRowPinned(row, true),
		unpin: () => setWorkRowPinned(row, false),
		movePinUp: () => {
			if (!dropdown) place.pinMove?.moveUp();
		},
		movePinDown: () => {
			if (!dropdown) place.pinMove?.moveDown();
		},
		copySessionId: () => {
			if (sessionId) void copyTextToClipboard(sessionId);
		},
		copyAgentId: () => {
			if (agentId) void copyTextToClipboard(agentId);
		},
		openBeside: () => openWorkRowBeside(row),
		mute: notifications.toggle,
		unmute: notifications.toggle,
		openWindow: () => {
			if (agent) void openAgentSessionWindow(agent.id, title, agentSourcePaneOwnerId(agent.id));
		},
		read: () => change({ operation: "read" }),
		unread: () => change({ operation: "unread" }),
		copy: () => {
			if (!dropdown && row.direct) void copyTextToClipboard(place.shortId(row.direct.conversation));
		},
		hide: () => change({ operation: "hide" }),
		restore: () => change({ operation: "restore" }),
		delete: () => {
			if (agent) window.setTimeout(() => openAgentRemovalDialog(agent), 0);
		},
	};
	const drawn = workRowMenuEntries({
		appAgent: agent !== undefined,
		resumeLabel: dropdown ? undefined : place.resume?.label,
		failedStart: failedStart && !dropdown ? (failedStart.onlyRemove ? "remove" : "retry") : undefined,
		inHeader: dropdown,
		hasSessionId: Boolean(sessionId),
		hasAgentId: Boolean(agentId),
		pinned: row.agent?.pinned !== undefined,
		pinMove: dropdown ? undefined : place.pinMove,
		notificationsMuted: notifications.muted,
		hasWindow: !!agent && !!agentSessionWindowTarget(agent),
		unread: row.direct && (row.direct.unread > 0 || markedUnread),
		hidden,
		canHide,
		roomBeside,
	});
	const parted = ({ action }: WorkRowMenuEntry) => action === "copy" || action === "delete" || action === "removeStart";
	const draw = (entry: WorkRowMenuEntry) => {
		const { action, label, disabled } = entry;
		const Icon = ICONS[action];
		const shortcut =
			action === "movePinUp"
				? moveUpHint
				: action === "movePinDown"
					? moveDownHint
					: "";
		return (
			<Fragment key={action}>
				{parted(entry) && <ContextMenuSeparator />}
				<Item onSelect={run[action]} disabled={disabled} variant={action === "delete" || action === "removeStart" ? "destructive" : "default"}>
					<Icon /> {label}
					{shortcut && (
						<span aria-hidden="true" className="ml-auto pl-4 text-meta text-muted-foreground">
							{shortcut}
						</span>
					)}
				</Item>
			</Fragment>
		);
	};
	// Resume, or another try of a failed start, leads the whole menu, before
	// the agent's own entries (#3407).
	const leads = ({ action }: WorkRowMenuEntry) => action === "resume" || action === "retryStart";
	const lead = drawn.filter(leads).map(draw);
	const rest = drawn.filter((entry) => !leads(entry));
	const firstParted = rest.findIndex(parted);
	const toggles = firstParted < 0 ? rest.length : firstParted;
	const entries = (
		<>
			{rest.slice(0, toggles).map(draw)}
			{agent && inviteAgent && (
				<Item onSelect={() => useTeamFlowsView.getState().open({ kind: "inviteAgent", agentId: agent.id, agentName: title })}>
					<UserPlus /> {t("team.flows.inviteAgent.open")}
				</Item>
			)}
			{agent && <AgentKeepAwakeItem agent={agent} Item={Item} />}
			{agent && <AgentFollowChecksItem agent={agent} Item={Item} />}
			{rest.slice(toggles).map(draw)}
		</>
	);
	const more = (
		<>
			{dropdown ? (
				<>
					{place.onOpenAbout && (
						<DropdownMenuItem onSelect={place.onOpenAbout}>
							<Info /> {t("work.side.tab.about")}
						</DropdownMenuItem>
					)}
					{place.onOpenPane && (
						<DropdownMenuItem onSelect={place.onOpenPane}>
							<LayoutGrid /> {t("work.conversation.openPane")}
						</DropdownMenuItem>
					)}
					{place.onOpenTerminal && (
						<DropdownMenuItem onSelect={place.onOpenTerminal}>
							<SquareTerminal /> {t("work.conversation.openTerminal")}
						</DropdownMenuItem>
					)}
					{place.onOpenShell && (
						<DropdownMenuItem onSelect={place.onOpenShell}>
							<SquareChevronRight /> {t("work.side.terminal.open")}
						</DropdownMenuItem>
					)}
					{place.agentItems}
				</>
			) : (
				<>
					<WorkSectionMenu names={place.names} current={section} move={move} create={onCreateSection} />
					{agent && <AgentManagerMenuItems agentIds={[agent.id]} />}
				</>
			)}
			{entries}
		</>
	);
	const footer = dropdown ? (
		<>
			<DropdownMenuSeparator />
			<DropdownMenuItem variant="destructive" onSelect={run.delete}>
				<Trash2 /> {t("common.deleteAgent")}
			</DropdownMenuItem>
		</>
	) : null;

	return (
		<>
			{slots?.label}
			{lead}
			{slots?.renameAndRestart}
			{agent && <WorkGoOnWithItem agent={agent} dropdown={dropdown} />}
			{more}
			{slots?.forkItems}
			{footer}
		</>
	);
}

/** The title opens a dropdown. List rows use right-click, Menu or Shift+F10. */
export function WorkRowMenu({ row, children, ...place }: WorkRowMenuProps) {
	const dropdown = "title" in place;
	const agent = row.agent?.app;
	const [open, setOpen] = useState(false);
	const [creating, setCreating] = useState(false);
	const move = (sectionName: string) => moveWorkRow(row, sectionName);
	// The row keeps its hover tint and action button while its menu is open.
	const trigger = dropdown ? children : (
		<div className="group/work-row-menu rounded-md data-[state=open]:bg-glass-tint-hover" onKeyDown={openContextMenuFromKey}>
			{children}
		</div>
	);
	return (
		<>
			{agent ? (
				<AgentContextMenu
					agent={agent}
					dropdown={dropdown}
					presentFork={(forked) => {
						useWorkNewStore.getState().close();
						useWorkConversationStore.getState().select(workRowKeyOf(forked));
					}}
					renderBody={(slots) => (
						<WorkRowMenuBody
							row={row}
							place={place}
							slots={slots}
							onCreateSection={() => setCreating(true)}
						/>
					)}
				>
					{trigger}
				</AgentContextMenu>
			) : (
				<ContextMenu onOpenChange={setOpen}>
					<ContextMenuTrigger asChild>{trigger}</ContextMenuTrigger>
					<ContextMenuContent className="min-w-60">
						{open && (
							<WorkRowMenuBody
								row={row}
								place={place}
								onCreateSection={() => setCreating(true)}
							/>
						)}
					</ContextMenuContent>
				</ContextMenu>
			)}
			{creating && <WorkSectionDialog move={move} close={() => setCreating(false)} />}
		</>
	);
}
