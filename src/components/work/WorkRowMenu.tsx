import { Bell, BellOff, Columns2, LayoutGrid, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { type WorkRow, workRowKeyOf } from "@/components/work/useWorkConversations";
import { useAgentNotificationsMute } from "@/lib/agents/agentNotificationMute";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { type WorkRowMenuAction, workRowMenuEntries } from "@/lib/work/workRowMenu";

const ICONS: Readonly<Record<WorkRowMenuAction, LucideIcon>> = {
	openBeside: Columns2,
	showInSpace: LayoutGrid,
	mute: BellOff,
	unmute: Bell,
};

/** The menu of a row of the new Work screen's list (#2965), on a right-click
 * and from the keyboard (the Menu key, Shift+F10), with focus back on the
 * row once it closes: the agent's own menu (`AgentContextMenu`: Rename, a
 * fork on a new worktree) around the row's entries (`workRowMenuEntries`).
 * A row with nothing to offer has no menu. */
export function WorkRowMenu({ row, children }: { row: WorkRow; children: ReactNode }) {
	const agent = row.agent?.app;
	const notifications = useAgentNotificationsMute(agent?.id);
	const select = useWorkConversationStore((state) => state.select);
	const openBeside = useWorkConversationStore((state) => state.openBeside);
	const run: Readonly<Record<WorkRowMenuAction, () => void>> = {
		openBeside: () => openBeside(row.key),
		showInSpace: () => agent && revealAgent(agent.id),
		mute: notifications.toggle,
		unmute: notifications.toggle,
	};
	const entries = workRowMenuEntries({
		appAgent: agent !== undefined,
		notificationsMuted: notifications.muted,
	}).map(({ action, label }) => {
		const Icon = ICONS[action];
		return (
			<ContextMenuItem key={action} onSelect={run[action]}>
				<Icon /> {label}
			</ContextMenuItem>
		);
	});
	// The row keeps its hover tint while its menu is open.
	const trigger = (
		<div className="rounded-md data-[state=open]:bg-glass-tint-hover" onKeyDown={openContextMenuFromKey}>
			{children}
		</div>
	);
	if (agent) {
		return (
			// A fork is an agent of its own: the list shows its row.
			<AgentContextMenu agent={agent} presentFork={(forked) => select(workRowKeyOf(forked))} more={entries}>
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
