import {
	Check,
	CircleSlash,
	Copy,
	MessageSquareReply,
	Pencil,
	Reply,
	ShieldX,
	SmilePlus,
	Trash2,
} from "lucide-react";
import { type ReactElement, type Ref, useContext, useEffect, useRef, useState } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { broughtFiles } from "@/components/files/broughtFiles";
import { OpenAgentTerminal } from "@/components/team/TeamAgentNow";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuItem,
	ContextMenuSeparator,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/lib/i18n";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentNow } from "@/components/team/useAgentNow";
import { readClipboardFiles } from "@/lib/ipc";
import { AGENT_STEP, canSendAgain, DELIVERY_LIMIT_MENU, DELIVERY_WAITING } from "@/lib/team/deliveryWait";
import type { MessageControls } from "@/lib/team/grantedControls";
import { nameInWords, principalNames } from "@/lib/team/principalLine";
import { type PrincipalId, principalName, type TeamMessage } from "@/lib/team/teamModel";
import { notDeliveredKey } from "@/lib/team/teamNotices";
import { copyTextToClipboard, showCopyFailure } from "@/lib/platform/clipboardWrite";
import { momentLabel } from "@/lib/ui/moment";
import type { ThreadSummary } from "@/lib/team/timelineRows";
import { MENU_SURFACE_CLASS, OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";

/** The reactions a hover offers. */
const QUICK_REACTIONS = ["👍", "✅", "👀", "🎉", "❤️", "🙏"] as const;

/** A message's own controls, on hover or focus: reply to it, react, reply
 * in thread, copy its words, and edit or delete one's own. The edit and delete buttons
 * are where focus returns when either is finished. A copy is confirmed in
 * its button. */
export function MessageActions({
	controls,
	body,
	editRef,
	deleteRef,
	takeDownRef,
	onReact,
	onAnswer,
	onReply,
	onEdit,
	onRemove,
	onTakeDown,
}: {
	controls: MessageControls;
	/** The message's words, as it was written. */
	body: string;
	editRef: Ref<HTMLButtonElement>;
	deleteRef: Ref<HTMLButtonElement>;
	takeDownRef: Ref<HTMLButtonElement>;
	onReact(emoji: string): void;
	/** Reply to this message in the conversation's box. */
	onAnswer(): void;
	onReply(opener: HTMLElement): void;
	onEdit(): void;
	onRemove(): void;
	onTakeDown(): void;
}) {
	const [menuOpen, setMenuOpen] = useState(false);
	const { status, copy } = useCopyFeedback();
	if (!Object.values(controls).some(Boolean)) return null;
	return (
		<div
			className={cn(
				MENU_SURFACE_CLASS,
				"absolute -top-3 right-1 z-10 flex items-center gap-0.5 p-0.5 opacity-0 transition-opacity duration-100 group-hover/message:opacity-100 focus-within:opacity-100",
				menuOpen && "opacity-100",
			)}
		>
			{controls.answer && (
				<Button
					type="button"
					variant="ghost"
					size="xs"
					className="px-1.5 font-normal text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground [&_svg]:size-3.5"
					onClick={onAnswer}
				>
					<Reply aria-hidden="true" />
					{t("team.message.answer")}
				</Button>
			)}
			{controls.react && (
				<DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
					<DropdownMenuTrigger asChild>
						<IconButton title={t("team.message.react")} className="size-6">
							<SmilePlus aria-hidden="true" />
						</IconButton>
					</DropdownMenuTrigger>
					<DropdownMenuContent
						align="end"
						className={cn(OPAQUE_SURFACE_CLASS, "flex w-auto min-w-0 gap-0.5 p-1")}
					>
						{QUICK_REACTIONS.map((emoji) => (
							<DropdownMenuItem
								key={emoji}
								className="my-0 size-7 shrink-0 justify-center p-0 text-base"
								onSelect={() => onReact(emoji)}
							>
								{emoji}
							</DropdownMenuItem>
						))}
					</DropdownMenuContent>
				</DropdownMenu>
			)}
			{controls.reply && (
				<IconButton
					title={t("team.message.reply")}
					className="size-6"
					onClick={(event) => onReply(event.currentTarget)}
				>
					<MessageSquareReply aria-hidden="true" />
				</IconButton>
			)}
			{controls.copy && (
				<IconButton
					title={t("common.copy")}
					className="size-6"
					onClick={() => void copy(body).then((outcome) => outcome === "failed" && showCopyFailure())}
				>
					{status === "copied" ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
				</IconButton>
			)}
			{controls.edit && (
				<IconButton ref={editRef} title={t("team.message.edit")} className="size-6" onClick={onEdit}>
					<Pencil aria-hidden="true" />
				</IconButton>
			)}
			{controls.remove && (
				<IconButton
					ref={deleteRef}
					title={t("team.message.delete")}
					className="size-6"
					onClick={onRemove}
				>
					<Trash2 aria-hidden="true" />
				</IconButton>
			)}
			{controls.takeDown && (
				<IconButton
					ref={takeDownRef}
					title={t("team.message.takeDown")}
					className="size-6"
					onClick={onTakeDown}
				>
					<ShieldX aria-hidden="true" />
				</IconButton>
			)}
		</div>
	);
}

/** The message's controls in words, on a right-click on it: what its
 * buttons do, without the reactions. `children` is the message, one
 * element. Each is done once the menu is closed, so that the field or the
 * question it opens keeps the focus. With nothing to offer, the right-click
 * is the system's. */
export function MessageMenu({
	controls,
	body,
	onAnswer,
	onReply,
	onEdit,
	onRemove,
	onTakeDown,
	children,
}: {
	controls: MessageControls;
	body: string;
	onAnswer(): void;
	onReply(): void;
	onEdit(): void;
	onRemove(): void;
	onTakeDown(): void;
	children: ReactElement;
}) {
	const chosen = useRef<() => void>(undefined);
	const item = (shown: boolean, label: string, icon: ReactElement, act: () => void, destructive = false) =>
		shown && (
			<ContextMenuItem
				variant={destructive ? "destructive" : "default"}
				onSelect={() => {
					chosen.current = act;
				}}
			>
				{icon}
				{label}
			</ContextMenuItem>
		);
	const ends = controls.remove || controls.takeDown;
	return (
		<ContextMenu>
			<ContextMenuTrigger
				asChild
				disabled={!controls.answer && !controls.reply && !controls.copy && !controls.edit && !ends}
			>
				{children}
			</ContextMenuTrigger>
			<ContextMenuContent
				onCloseAutoFocus={() => {
					const act = chosen.current;
					chosen.current = undefined;
					// After the menu gave the focus back, as a pane's menu does.
					if (act) window.queueMicrotask(act);
				}}
			>
				{item(controls.answer, t("team.message.answer"), <Reply aria-hidden="true" />, onAnswer)}
				{item(controls.reply, t("team.message.reply"), <MessageSquareReply aria-hidden="true" />, onReply)}
				{item(controls.copy, t("common.copy"), <Copy aria-hidden="true" />, () => void copyTextToClipboard(body))}
				{item(controls.edit, t("team.message.edit"), <Pencil aria-hidden="true" />, onEdit)}
				{ends && (controls.answer || controls.reply || controls.copy || controls.edit) && <ContextMenuSeparator />}
				{item(controls.remove, t("team.message.delete"), <Trash2 aria-hidden="true" />, onRemove, true)}
				{item(controls.takeDown, t("team.message.takeDown"), <ShieldX aria-hidden="true" />, onTakeDown, true)}
			</ContextMenuContent>
		</ContextMenu>
	);
}

/** Editing one's own message in place. The text stays while the host
 * answers, and stays if it refuses. */
export function EditBody({
	toAgent,
	body,
	busy,
	closed,
	onFiles,
	onSave,
	onCancel,
}: {
	body: string;
	toAgent: boolean;
	busy: boolean;
	/** Nothing is written in the conversation now: the words stay here. */
	closed: boolean;
	onFiles(): void;
	onSave(body: string): void;
	onCancel(): void;
}) {
	const [draft, setDraft] = useState(body);
	const mounted = useRef(true);
	useEffect(() => {
		mounted.current = true;
		return () => {
			mounted.current = false;
		};
	}, []);
	const onNativePaste = () => {
		void readClipboardFiles().then(
			(payloads) => {
				if (mounted.current && payloads.length > 0) onFiles();
			},
			() => {
				if (mounted.current) onFiles();
			},
		);
	};
	const save = () => {
		if (busy || closed) return;
		if (draft.trim() && draft !== body) onSave(draft);
		else onCancel();
	};
	return (
		<div className="flex flex-col gap-1">
			<Textarea
				autoFocus
				value={draft}
				aria-label={t("team.message.editLabel")}
				aria-busy={busy || undefined}
				className="min-h-16 resize-none text-[length:inherit]"
				{...broughtFiles<HTMLTextAreaElement>(onFiles, onNativePaste)}
				onChange={(event) => setDraft(event.target.value)}
				onKeyDown={(event) => {
					if (event.key === "Escape") {
						event.preventDefault();
						onCancel();
					} else if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
						event.preventDefault();
						save();
					}
				}}
			/>
			<p className="m-0 text-meta text-muted-foreground">
				{t("team.message.editHint")}
				{toAgent && ` · ${t("team.message.agentEditHint")}`}
			</p>
		</div>
	);
}

export function Reactions({
	message,
	viewer,
	canReact,
	onToggle,
}: {
	message: TeamMessage;
	viewer: PrincipalId;
	canReact: boolean;
	onToggle(emoji: string, on: boolean): void;
}) {
	const { snapshot } = useTeamChannels();
	const reactions = message.reactions ?? [];
	if (reactions.length === 0) return null;
	return (
		<div className="flex flex-wrap gap-1">
			{reactions.map((reaction) => {
				const mine = reaction.by.includes(viewer);
				return (
					<button
						key={reaction.emoji}
						type="button"
						aria-pressed={mine}
						disabled={!canReact}
						title={principalNames(snapshot.directory, reaction.by)}
						className={cn(
							"flex h-6 items-center gap-1 rounded-full border px-2 text-meta outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50",
							mine
								? "border-foreground/25 bg-glass-tint-selected text-foreground"
								: "border-glass-hairline text-muted-foreground hover:bg-glass-tint-hover",
						)}
						onClick={() => onToggle(reaction.emoji, !mine)}
					>
						<span className="text-[13px] leading-none">{reaction.emoji}</span>
						<span className="tabular-nums">{reaction.by.length}</span>
					</button>
				);
			})}
		</div>
	);
}

export function ThreadLine({
	thread,
	onOpen,
}: {
	thread: ThreadSummary;
	onOpen(opener: HTMLElement): void;
}) {
	const { snapshot } = useTeamChannels();
	return (
		<button
			type="button"
			className="-ml-1 flex h-6 w-fit items-center gap-1.5 rounded-md px-1 text-meta outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50"
			onClick={(event) => onOpen(event.currentTarget)}
		>
			<span className="flex items-center gap-0.5">
				{thread.repliers.map((id) => (
					<TeamAvatar key={id} principal={snapshot.directory.get(id)} size={16} />
				))}
			</span>
			<span className="font-medium text-foreground">
				{thread.replies === 1
					? t("team.thread.replies.one")
					: t("team.thread.replies", { count: thread.replies })}
			</span>
			{thread.lastReplyAtMs !== undefined && (
				<span className="text-muted-foreground tabular-nums">
					{momentLabel(thread.lastReplyAtMs, Date.now())}
				</span>
			)}
		</button>
	);
}

function StepWords({ agent }: { agent: string }) {
	const { snapshot } = useTeamChannels();
	const principal = snapshot.directory.get(agent);
	const now = useAgentNow(principal, undefined);
	const compacting = now?.kind === "responding" && now.compactingSinceMs !== undefined;
	const app = useIndexedAgent(principal?.kind === "agent" ? principal.agentId ?? "" : "");
	const title = useAgentTitle(compacting ? app : undefined);
	return t(compacting ? "team.notDelivered.compacting" : "team.notDelivered.agentStep", {
		agent: nameInWords(title ?? principalName(snapshot.directory, agent)),
	});
}

/** Whom a message did not reach, and why. `onSendAgain` sends it again to an
 * agent that never got it or may not have, where `sendsAgain` offers that. */
export function NotDeliveredLines({
	message,
	busy = false,
	sendsAgain,
	onSendAgain,
}: {
	message: TeamMessage;
	busy?: boolean;
	sendsAgain?(agent: PrincipalId): boolean;
	onSendAgain?(agent: PrincipalId): void;
}) {
	const { snapshot } = useTeamChannels();
	const openTerminal = useContext(OpenAgentTerminal);
	if (!message.notDelivered?.length) return null;
	return (
		<ul className="m-0 flex list-none flex-col gap-0.5 p-0">
			{message.notDelivered.map((each) => (
				<li
					key={`${each.agent}:${each.reason}`}
					data-slot="team-not-delivered"
					className="flex items-baseline gap-1.5 text-meta text-muted-foreground"
				>
					<CircleSlash aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
					<span className="flex min-w-0 flex-wrap items-baseline gap-x-1.5">
					<span>
						{each.reason === AGENT_STEP ? (
							<StepWords agent={each.agent} />
						) : each.reason === DELIVERY_LIMIT_MENU ? (
							each.untilMs !== undefined && each.untilMs > Date.now()
								? t("team.notDelivered.limitMenuWithReset", { time: momentLabel(each.untilMs, Date.now()) })
								: t("team.notDelivered.limitMenu")
						) : (
							t(notDeliveredKey(each.reason), {
								agent: nameInWords(principalName(snapshot.directory, each.agent)),
							})
						)}
					</span>
					{each.untilMs !== undefined && each.reason !== DELIVERY_LIMIT_MENU && (
						<span className="shrink-0 tabular-nums">
							{t("team.notDelivered.until", { time: momentLabel(each.untilMs, Date.now()) })}
						</span>
					)}
					{(each.reason === DELIVERY_WAITING || each.reason === DELIVERY_LIMIT_MENU) && openTerminal && (
						<Button type="button" variant="link" size="xs" className="h-auto shrink-0 px-0 text-meta leading-[inherit]" onClick={openTerminal}>
							{t("work.conversation.openTerminal")}
						</Button>
					)}
					{canSendAgain(each.reason) && sendsAgain?.(each.agent) && (
						<Button type="button" variant="link" size="xs" className="h-auto shrink-0 px-0 text-meta leading-[inherit]" disabled={busy} onClick={() => onSendAgain?.(each.agent)}>
							{t("team.notDelivered.sendAgain")}
						</Button>
					)}
					</span>
				</li>
			))}
		</ul>
	);
}
