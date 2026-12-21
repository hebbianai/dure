import { CircleSlash } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useMemo, useState } from "react";
import {
	AgentChatVirtualTimeline,
	type ChatTimelineContent,
} from "@/components/agents/chat/AgentChatVirtualTimeline";
import { MessagePictures } from "@/components/agents/chat/MessagePictures";
import { teamPictures } from "@/components/team/TeamAttachments";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { TeamMilestoneRow } from "@/components/team/TeamMilestoneRow";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ConversationKey } from "@/lib/team/teamModel";
import { dayLabel } from "@/lib/team/teamTime";
import type { TimelineRow } from "@/lib/team/timelineRows";

/** How long the message the person went to stays marked. */
export const JUMP_MARK_MS = 1800;

/** A line across the timeline with its words at the start: a day, how many
 * replies follow a thread's root, or where the reader's unread messages
 * begin. */
function RuleLine({ label, tone }: { label: string; tone: "quiet" | "unread" }) {
	return (
		<div className="flex items-center gap-2 pt-4 pb-1">
			<span
				className={
					tone === "unread"
						? "shrink-0 text-meta font-medium text-status-warn"
						: "shrink-0 text-meta font-medium text-muted-foreground"
				}
			>
				{label}
			</span>
			<span
				aria-hidden="true"
				className={
					tone === "unread"
					? "h-px flex-1 bg-status-warn/35"
					: "h-px flex-1 bg-glass-hairline"
				}
			/>
		</div>
	);
}

/** One more row on a timeline: above the message `beforeSeq`, or last. */
export interface TimelineExtraRow {
	key: string;
	beforeSeq?: number;
	content: ReactNode;
}

/** The rows of a conversation or a thread on the chat timeline every Dure
 * conversation uses: windowed, following the newest row, keeping its place
 * when older rows arrive above, and saying whether the newest is on screen. */
export function TeamTimeline({
	conversation,
	rows,
	granted,
	inThread,
	onOpenThread,
	onLatestShown,
	rowsAtEnd = false,
	extra,
}: {
	conversation: ConversationKey;
	rows: readonly TimelineRow[];
	granted: readonly string[];
	inThread: boolean;
	onOpenThread(root: number, opener: HTMLElement): void;
	/** Told whether the newest message is on screen. */
	onLatestShown?: (shown: boolean) => void;
	/** A few messages sit above the box they are answered in. */
	rowsAtEnd?: boolean;
	/** Shown only while its message is among the rows, when it names one. */
	extra?: TimelineExtraRow;
}) {
	// "Today" becomes "Yesterday" at midnight without a new row.
	const dayStart = useLocalDayTick();
	// The message the person asked to see (`goToMessage`), while it is among
	// the rows: brought on screen once, and marked for a moment.
	const messageJump = useChannelsView((state) => state.messageJump);
	const clearMessageJump = useChannelsView((state) => state.clearMessageJump);
	const [highlightedKey, setHighlightedKey] = useState<string | null>(null);
	const showRow = useMemo(() => {
		if (!messageJump || messageJump.conversation !== conversation) return undefined;
		const key = `message:${messageJump.seq}`;
		return rows.some((row) => row.key === key) ? { key, token: messageJump.id } : undefined;
	}, [messageJump, conversation, rows]);
	useEffect(() => {
		if (!showRow) return;
		setHighlightedKey(showRow.key);
		clearMessageJump(showRow.token);
	}, [showRow, clearMessageJump]);
	// Its own effect: taking the request above ends that one, and would end
	// this timer with it.
	useEffect(() => {
		if (highlightedKey === null) return;
		const timer = setTimeout(() => setHighlightedKey(null), JUMP_MARK_MS);
		return () => clearTimeout(timer);
	}, [highlightedKey]);
	// The keyboard and a screen reader go on from the message too. It is
	// focused as its row comes to be, which for a far one is after the
	// scroll, and without a scroll of the browser's own.
	const focusMarked = useCallback((row: HTMLDivElement | null) => row?.focus({ preventScroll: true }), []);
	const items = useMemo<ChatTimelineContent[]>(() => {
		return rows.map((row): ChatTimelineContent => {
			if (row.kind === "day") {
				return {
					key: row.key,
					content: <RuleLine tone="quiet" label={dayLabel(row.dayStartMs, dayStart)} />,
				};
			}
			if (row.kind === "replies") {
				return {
					key: row.key,
					content: (
						<RuleLine
							tone="quiet"
							label={
								row.count === 1
									? t("team.thread.replies.one")
									: t("team.thread.replies", { count: row.count })
							}
						/>
					),
				};
			}
			if (row.kind === "unread") {
				return {
					key: row.key,
					content: <RuleLine tone="unread" label={t("team.timeline.new")} />,
				};
			}
			if (row.kind === "missing") {
				return {
					key: row.key,
					content: (
						<p
							role="status"
							data-slot="team-messages-missing"
							className="m-0 grid grid-cols-[1.5rem_minmax(0,1fr)] items-start gap-x-2.5 py-1 text-meta text-muted-foreground"
						>
							<CircleSlash aria-hidden="true" className="mt-px size-3.5 justify-self-center" />
							{t("team.messages.missing")}
						</p>
					),
				};
			}
			if (row.kind === "milestone") {
				return { key: row.key, content: <TeamMilestoneRow milestone={row.milestone} /> };
			}
			const highlighted = highlightedKey === row.key;
			return {
				key: row.key,
				// A question keeps its unsent choice while it scrolls away.
				keepMounted: row.message.ask?.response !== undefined && row.message.ask.state === "open",
				content: (
					<div
						ref={highlighted ? focusMarked : undefined}
						tabIndex={-1}
						data-highlighted={highlighted ? "true" : undefined}
						className={
							highlighted
								? "rounded-md bg-glass-tint-selected/70 outline-none transition-colors"
								: "outline-none transition-colors"
						}
					>
						<TeamMessageRow
							conversation={conversation}
							message={row.message}
							grouped={row.grouped}
							thread={row.thread}
							granted={granted}
							inThread={inThread}
							onOpenThread={onOpenThread}
						/>
					</div>
				),
			};
		});
	}, [conversation, rows, granted, inThread, onOpenThread, dayStart, highlightedKey, focusMarked]);
	const shown = useMemo(() => {
		if (!extra) return items;
		const row = { key: extra.key, content: extra.content };
		if (extra.beforeSeq === undefined) return [...items, row];
		const at = rows.findIndex((each) => each.kind === "message" && each.message.seq === extra.beforeSeq);
		return at < 0 ? items : [...items.slice(0, at), row, ...items.slice(at)];
	}, [items, rows, extra]);
	const { actions } = useTeamChannels();
	const pictures = useMemo(
		() =>
			teamPictures(
				actions,
				conversation,
				rows.flatMap((row) => (row.kind === "message" ? [row.message] : [])),
			),
		[actions, conversation, rows],
	);
	return (
		<MessagePictures pictures={pictures}>
			<AgentChatVirtualTimeline
				items={shown}
				layout="start"
				rowsAtEnd={rowsAtEnd}
				onAtEndChange={onLatestShown}
				showRow={showRow}
			/>
		</MessagePictures>
	);
}
