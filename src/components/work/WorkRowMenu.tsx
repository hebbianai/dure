import { Bell, BellOff, Columns2, Copy, Eye, EyeOff, type LucideIcon, Mail, MailOpen, Pin, PinOff, SquareArrowOutUpRight, Trash2 } from "lucide-react";
import { Fragment, type ReactNode, useState } from "react";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { AgentManagerMenuItems } from "@/components/agents/AgentManagerMenu";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuSeparator,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { type WorkRow, useRowName, workRowKeyOf } from "@/components/work/useWorkConversations";
import { pinWorkRow, useWorkRowPinned } from "@/components/work/useWorkRowPinned";
import { WorkSectionDialog, WorkSectionMenu } from "@/components/work/WorkSectionMenu";
import { useAgentNotificationsMute } from "@/lib/agents/agentNotificationMute";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { agentSourcePaneOwnerId } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { showErrorToast } from "@/lib/toast";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { hasRoomBeside } from "@/lib/work/openConversations";
import { openWorkRowBeside } from "@/lib/work/openWorkRowBeside";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { changeWorkRow } from "@/lib/work/workListActions";
import { type WorkRowMenuAction, workRowMenuEntries } from "@/lib/work/workRowMenu";
import { rowChoices, type WorkListChange, type WorkListChoices } from "@/lib/work/workSections";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";

const ICONS: Readonly<Record<WorkRowMenuAction, LucideIcon>> = {
	pin: Pin,
	unpin: PinOff,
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

/** The menu of a row of the new Work screen's list (#2965), on a right-click
 * and from the keyboard (the Menu key, Shift+F10), with focus back on the
 * row once it closes: the agent's own menu (`AgentContextMenu`: Rename, a
 * fork on a new worktree) around the row's entries (`workRowMenuEntries`).
 * Even a conversation without an app agent can move to a section. */
export function WorkRowMenu({ row, children, choices, names, shortId }: {
	row: WorkRow;
	children: ReactNode;
	choices: WorkListChoices;
	names: readonly string[];
	shortId(id: string): string;
}) {
	const agent = row.agent?.app;
	const title = useRowName(row);
	const [creating, setCreating] = useState(false);
	const { section, hidden, canHide, markedUnread } = rowChoices(row, choices);
	const change = (action: WorkListChange) => {
		void changeWorkRow(row, action).catch(() => showErrorToast(t("work.row.saveFailed")));
	};
	const move = (name: string) => change(name ? { operation: "move", section: name } : { operation: "ungroup" });
	const notifications = useAgentNotificationsMute(agent?.id);
	const select = useWorkConversationStore((state) => state.select);
	const roomBeside = useWorkConversationStore((state) => hasRoomBeside(state, row.key, state.room));
	const pinned = useWorkRowPinned(row);
	const run: Readonly<Record<WorkRowMenuAction, () => void>> = {
		pin: () => pinWorkRow(row, true),
		unpin: () => pinWorkRow(row, false),
		openBeside: () => openWorkRowBeside(row),
		mute: notifications.toggle,
		unmute: notifications.toggle,
		openWindow: () => {
			if (agent) void openAgentSessionWindow(agent.id, title, agentSourcePaneOwnerId(agent.id));
		},
		read: () => change({ operation: "read" }),
		unread: () => change({ operation: "unread" }),
		copy: () => {
			if (row.direct) void copyTextToClipboard(shortId(row.direct.conversation));
		},
		hide: () => change({ operation: "hide" }),
		restore: () => change({ operation: "restore" }),
		delete: () => {
			if (agent) window.setTimeout(() => openAgentRemovalDialog(agent), 0);
		},
	};
	const entries = workRowMenuEntries({
		appAgent: agent !== undefined,
		notificationsMuted: notifications.muted,
		hasWindow: !!agent && !!agentSessionWindowTarget(agent),
		unread: row.direct && (row.direct.unread > 0 || markedUnread),
		hidden,
		canHide,
		roomBeside,
		pinned,
	}).map(({ action, label, disabled }) => {
		const Icon = ICONS[action];
		return (
			<Fragment key={action}>
				{(action === "copy" || action === "delete") && <ContextMenuSeparator />}
				<ContextMenuItem onSelect={run[action]} disabled={disabled} variant={action === "delete" ? "destructive" : "default"}>
					<Icon /> {label}
				</ContextMenuItem>
			</Fragment>
		);
	});
	const more = (
		<>
			<WorkSectionMenu names={names} current={section} move={move} create={() => setCreating(true)} />
			{agent && <AgentManagerMenuItems agentIds={[agent.id]} />}
			{entries}
		</>
	);
	// The row keeps its hover tint while its menu is open.
	const trigger = (
		<div className="rounded-md data-[state=open]:bg-glass-tint-hover" onKeyDown={openContextMenuFromKey}>
			{children}
		</div>
	);
	return (
		<>
			{agent ? (
				<AgentContextMenu agent={agent} presentFork={(forked) => select(workRowKeyOf(forked))} more={more}>
					{trigger}
				</AgentContextMenu>
			) : (
				<ContextMenu>
					<ContextMenuTrigger asChild>{trigger}</ContextMenuTrigger>
					<ContextMenuContent className="min-w-60">{more}</ContextMenuContent>
				</ContextMenu>
			)}
			{creating && <WorkSectionDialog move={move} close={() => setCreating(false)} />}
		</>
	);
}
