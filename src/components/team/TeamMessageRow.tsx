import {
	CircleSlash,
	MessageSquareReply,
	Pencil,
	SmilePlus,
	Trash2,
} from "lucide-react";
import { memo, useMemo, useState } from "react";
import { TeamAttachments } from "@/components/team/TeamAttachments";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamQuestion } from "@/components/team/TeamQuestion";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { IconButton } from "@/components/ui/icon-button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/lib/i18n";
import { type MessageControls, messageControls } from "@/lib/team/grantedControls";
import { principalNames, teamPrincipalLine } from "@/lib/team/principalLine";
import { clockTime } from "@/lib/team/teamTime";
import {
	type PrincipalId,
	principalName,
	type TeamMessage,
} from "@/lib/team/teamModel";
import { notDeliveredKey } from "@/lib/team/teamNotices";
import type { ThreadSummary } from "@/lib/team/timelineRows";
import { MENU_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";

/** The reactions a hover offers at once; any other comes from the keyboard. */
const QUICK_REACTIONS = ["👍", "✅", "👀", "🎉", "❤️", "🙏"] as const;

function MessageActions({
	controls,
	onReact,
	onReply,
	onEdit,
	onRemove,
}: {
	controls: MessageControls;
	onReact(emoji: string): void;
	onReply(): void;
	onEdit(): void;
	onRemove(): void;
}) {
	const [menuOpen, setMenuOpen] = useState(false);
	if (!controls.react && !controls.reply && !controls.edit && !controls.remove)
		return null;
	return (
		<div
			className={cn(
				MENU_SURFACE_CLASS,
				"absolute -top-3 right-1 z-10 flex items-center gap-0.5 p-0.5 opacity-0 transition-opacity duration-100 group-hover/message:opacity-100 focus-within:opacity-100",
				menuOpen && "opacity-100",
			)}
		>
			{controls.react && (
				<DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
					<DropdownMenuTrigger asChild>
						<IconButton title={t("team.message.react")} className="size-6">
							<SmilePlus aria-hidden="true" />
						</IconButton>
					</DropdownMenuTrigger>
					<DropdownMenuContent align="end" className="flex min-w-0 gap-0.5 p-1">
						{QUICK_REACTIONS.map((emoji) => (
							<DropdownMenuItem
								key={emoji}
								className="size-7 justify-center p-0 text-base"
								onSelect={() => onReact(emoji)}
							>
								{emoji}
							</DropdownMenuItem>
						))}
					</DropdownMenuContent>
				</DropdownMenu>
			)}
			{controls.reply && (
				<IconButton title={t("team.message.reply")} className="size-6" onClick={onReply}>
					<MessageSquareReply aria-hidden="true" />
				</IconButton>
			)}
			{controls.edit && (
				<IconButton title={t("team.message.edit")} className="size-6" onClick={onEdit}>
					<Pencil aria-hidden="true" />
				</IconButton>
			)}
			{controls.remove && (
				<IconButton title={t("team.message.delete")} className="size-6" onClick={onRemove}>
					<Trash2 aria-hidden="true" />
				</IconButton>
			)}
		</div>
	);
}

function EditBody({
	body,
	onSave,
	onCancel,
}: {
	body: string;
	onSave(body: string): void;
	onCancel(): void;
}) {
	const [draft, setDraft] = useState(body);
	const save = () => {
		if (draft.trim() && draft !== body) onSave(draft);
		else onCancel();
	};
	return (
		<div className="flex flex-col gap-1">
			<Textarea
				autoFocus
				value={draft}
				aria-label={t("team.message.editLabel")}
				className="min-h-16 resize-none text-[length:inherit]"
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
			<p className="m-0 text-meta text-muted-foreground">{t("team.message.editHint")}</p>
		</div>
	);
}

function Reactions({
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

function ThreadLine({
	thread,
	onOpen,
}: {
	thread: ThreadSummary;
	onOpen(): void;
}) {
	const { snapshot } = useTeamChannels();
	return (
		<button
			type="button"
			className="-ml-1 flex h-6 w-fit items-center gap-1.5 rounded-md px-1 text-meta outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50"
			onClick={onOpen}
		>
			<span className="flex items-center gap-0.5">
				{thread.repliers.map((id) => (
					<TeamAvatar key={id} principal={snapshot.directory[id]} size={16} />
				))}
			</span>
			<span className="font-medium text-foreground">
				{thread.replies === 1
					? t("team.thread.replies.one")
					: t("team.thread.replies", { count: thread.replies })}
			</span>
			{thread.lastReplyAtMs !== undefined && (
				<span className="text-muted-foreground tabular-nums">
					{clockTime(thread.lastReplyAtMs)}
				</span>
			)}
		</button>
	);
}

function NotDeliveredLines({ message }: { message: TeamMessage }) {
	const { snapshot } = useTeamChannels();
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
					<span>
						{t(notDeliveredKey(each.reason), {
							agent: principalName(snapshot.directory, each.agent),
						})}
					</span>
					{each.untilMs !== undefined && (
						<span className="shrink-0 tabular-nums">
							{t("team.notDelivered.until", { time: clockTime(each.untilMs) })}
						</span>
					)}
				</li>
			))}
		</ul>
	);
}

/** One message in a conversation or a thread: its author line (left out
 * when it continues the same author's run), its body as the one renderer
 * reads it, then what hangs off it — files, a question, reactions, its
 * thread, deliveries an agent did not get. Its own controls show on hover
 * and only for what the host grants; a delete is confirmed in the row. */
export const TeamMessageRow = memo(function TeamMessageRow({
	message,
	grouped,
	thread,
	granted,
	inThread,
	onOpenThread,
}: {
	message: TeamMessage;
	grouped: boolean;
	thread?: ThreadSummary;
	granted: readonly string[];
	inThread: boolean;
	onOpenThread(root: number): void;
}) {
	const { snapshot, actions } = useTeamChannels();
	const { directory, viewer } = snapshot;
	const [mode, setMode] = useState<"read" | "edit" | "confirmDelete">("read");
	const author = directory[message.author];
	const controls = messageControls(granted, message, viewer, inThread);
	const mentioned = useMemo(
		() => message.mentions.flatMap((id) => directory[id] ?? []),
		[message.mentions, directory],
	);
	const deleted = message.deletedAtMs !== undefined;
	const showHeader = !grouped;
	const line = author && teamPrincipalLine(snapshot, author);

	return (
		<article
			data-slot="team-message"
			aria-label={author?.name}
			className={cn(
				"group/message relative -mx-2 grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 rounded-md px-2 py-0.5 hover:bg-glass-tint-hover/60",
				showHeader && "mt-3",
				mode !== "read" && "bg-glass-tint-hover/60",
			)}
		>
			{showHeader && <TeamAvatar principal={author} size={24} className="row-span-2 mt-0.5" />}
			{showHeader && (
				<header className="col-start-2 flex h-6 min-w-0 items-baseline gap-1.5 pt-0.5">
					<span className="truncate text-xs font-medium text-foreground">
						{author?.name ?? message.author}
					</span>
					{line && <span className="shrink-0 truncate text-meta text-muted-foreground">{line}</span>}
					{message.onBehalfOf && message.onBehalfOf.length > 0 && (
						<span className="shrink-0 truncate text-meta text-muted-foreground">
							{t("team.message.forPeople", { names: principalNames(directory, message.onBehalfOf) })}
						</span>
					)}
					<time
						dateTime={new Date(message.createdAtMs).toISOString()}
						className="shrink-0 text-meta text-muted-foreground tabular-nums"
					>
						{clockTime(message.createdAtMs)}
					</time>
					{message.editedAtMs !== undefined && !deleted && (
						<span className="shrink-0 text-meta text-muted-foreground">
							{t("team.message.edited")}
						</span>
					)}
				</header>
			)}
			<div className="col-start-2 flex min-w-0 flex-col gap-1.5">
				{deleted ? (
					<p className="m-0 text-muted-foreground italic">{t("team.message.deleted")}</p>
				) : mode === "edit" ? (
					<EditBody
						body={message.body}
						onCancel={() => setMode("read")}
						onSave={(body) => {
							setMode("read");
							void actions.edit(message.conversation, message.seq, body);
						}}
					/>
				) : (
					<TeamMessageContent
						body={message.body}
						mentions={mentioned}
						viewer={viewer}
						// A reading line length, whatever the column's width.
						className="max-w-[75ch]"
					/>
				)}
				{!deleted && <TeamAttachments message={message} />}
				{!deleted && message.question && <TeamQuestion message={message} />}
				{!deleted && (
					<Reactions
						message={message}
						viewer={viewer}
						canReact={controls.react}
						onToggle={(emoji, on) =>
							void actions.react(message.conversation, message.seq, emoji, on)
						}
					/>
				)}
				{thread && <ThreadLine thread={thread} onOpen={() => onOpenThread(message.seq)} />}
				<NotDeliveredLines message={message} />
				{mode === "confirmDelete" && (
					<InlineConfirmRow
						question={t("team.message.deleteQuestion")}
						confirmLabel={t("team.message.delete")}
						cancelLabel={t("common.cancel")}
						onCancel={() => setMode("read")}
						onConfirm={() => {
							setMode("read");
							void actions.remove(message.conversation, message.seq);
						}}
					/>
				)}
			</div>
			{mode === "read" && (
				<MessageActions
					controls={controls}
					onReact={(emoji) => {
						const given = message.reactions?.some(
							(reaction) => reaction.emoji === emoji && reaction.by.includes(viewer),
						);
						void actions.react(message.conversation, message.seq, emoji, !given);
					}}
					onReply={() => onOpenThread(message.seq)}
					onEdit={() => setMode("edit")}
					onRemove={() => setMode("confirmDelete")}
				/>
			)}
		</article>
	);
});
