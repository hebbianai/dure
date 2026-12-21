import { AppWindow, Bell, BellOff, ChevronDown, Copy, Info, LayoutGrid, type LucideIcon, Pin, PinOff, Trash2 } from "lucide-react";
import { type ReactNode, useMemo } from "react";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { setWorkRowPinned, type WorkRow, workRowKeyOf } from "@/components/work/useWorkConversations";
import { useAgentNotificationsMute } from "@/lib/agents/agentNotificationMute";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { type WorkRowMenuAction, workRowMenuEntries } from "@/lib/work/workRowMenu";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";

const ICONS: Readonly<Record<WorkRowMenuAction, LucideIcon>> = {
	pin: Pin,
	unpin: PinOff,
	copySessionId: Copy,
	showInSpace: LayoutGrid,
	mute: BellOff,
	unmute: Bell,
};

/** The title is a button only when the app owns the agent's actions. */
export function WorkConversationTitle({
	row,
	name,
	onOpenAbout,
}: {
	row: WorkRow;
	name: string;
	onOpenAbout?: () => void;
}) {
	return (
		<h1 className="m-0 min-w-0 truncate text-xs font-medium text-foreground">
			{row.agent ? (
				<WorkRowMenu row={row} title={name} onOpenAbout={onOpenAbout}>
					<button
						type="button"
						className="flex h-7 max-w-full items-center gap-1 rounded-full px-2 hover:bg-glass-tint-hover focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring data-[state=open]:bg-glass-tint-selected"
					>
						<span className="truncate">{name}</span>
						<ChevronDown aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
					</button>
				</WorkRowMenu>
			) : <span className="pl-2">{name}</span>}
		</h1>
	);
}

/** Resolve the source pane only when the menu is open. The session window
 * returns control to that pane on close, just as it does from WorkDetail. */
function WorkWindowItem({ agentId, title }: { agentId: string; title: string }) {
	const ids = useMemo(() => [agentId], [agentId]);
	const target = useAgentRevealTargets(ids).get(agentId);
	const owner = target?.kind === "pane" ? `${target.desktopId}:${target.panelId}` : undefined;
	return (
		<DropdownMenuItem onSelect={() => void openAgentSessionWindow(agentId, title, owner)}>
			<AppWindow /> {t("common.openInNewWindow")}
		</DropdownMenuItem>
	);
}

/** The title opens a dropdown. List rows use right-click, Menu or Shift+F10. */
export function WorkRowMenu({
	row,
	children,
	title,
	onOpenAbout,
}: {
	row: WorkRow;
	children: ReactNode;
	title?: string;
	onOpenAbout?: () => void;
}) {
	const dropdown = title !== undefined;
	const Item = dropdown ? DropdownMenuItem : ContextMenuItem;
	const agent = row.agent?.app;
	const sessionId = agent?.sessionId;
	const notifications = useAgentNotificationsMute(agent?.id);
	const select = useWorkConversationStore((state) => state.select);
	const run: Readonly<Record<WorkRowMenuAction, () => void>> = {
		pin: () => setWorkRowPinned(row, true),
		unpin: () => setWorkRowPinned(row, false),
		copySessionId: () => {
			if (sessionId) void copyTextToClipboard(sessionId);
		},
		showInSpace: () => agent && revealAgent(agent.id),
		mute: notifications.toggle,
		unmute: notifications.toggle,
	};
	const entries = workRowMenuEntries({
		appAgent: agent !== undefined,
		inHeader: dropdown,
		hasSessionId: Boolean(sessionId),
		pinned: row.agent?.pinned,
		notificationsMuted: notifications.muted,
	}).map(({ action, label }) => {
		const Icon = ICONS[action];
		return (
			<Item key={action} onSelect={run[action]}>
				<Icon /> {label}
			</Item>
		);
	});
	// The row keeps its hover tint while its menu is open.
	const trigger = dropdown ? children : (
		<div className="rounded-md data-[state=open]:bg-glass-tint-hover" onKeyDown={openContextMenuFromKey}>
			{children}
		</div>
	);
	if (agent) {
		return (
			// A fork is an agent of its own: the list shows its row.
			<AgentContextMenu
				agent={agent}
				dropdown={dropdown}
				presentFork={(forked) => select(workRowKeyOf(forked))}
				more={
					<>
						{dropdown && onOpenAbout && (
							<DropdownMenuItem onSelect={onOpenAbout}>
								<Info /> {t("work.side.tab.about")}
							</DropdownMenuItem>
						)}
						{entries}
						{dropdown && agentSessionWindowTarget(agent) && (
							<WorkWindowItem agentId={agent.id} title={title} />
						)}
					</>
				}
				footer={dropdown && (
					<>
						<DropdownMenuSeparator />
						<DropdownMenuItem
							variant="destructive"
							onSelect={() => window.setTimeout(() => openAgentRemovalDialog(agent), 0)}
						>
							<Trash2 /> {t("common.deleteAgent")}
						</DropdownMenuItem>
					</>
				)}
			>
				{trigger}
			</AgentContextMenu>
		);
	}
	if (entries.length === 0) return children;
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>{trigger}</ContextMenuTrigger>
			<ContextMenuContent className="min-w-60">{entries}</ContextMenuContent>
		</ContextMenu>
	);
}
