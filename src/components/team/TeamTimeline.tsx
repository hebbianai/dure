import { CircleSlash } from "lucide-react";
import { type ReactNode, useMemo } from "react";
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
import type { ConversationKey } from "@/lib/team/teamModel";
import { dayLabel } from "@/lib/team/teamTime";
import type { TimelineRow } from "@/lib/team/timelineRows";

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
			return {
				key: row.key,
				// A question keeps its unsent choice while it scrolls away.
				keepMounted: row.message.ask?.response !== undefined && row.message.ask.state === "open",
				content: (
					<TeamMessageRow
						conversation={conversation}
						message={row.message}
						grouped={row.grouped}
						thread={row.thread}
						granted={granted}
						inThread={inThread}
						onOpenThread={onOpenThread}
					/>
				),
			};
		});
	}, [conversation, rows, granted, inThread, onOpenThread, dayStart]);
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
			<AgentChatVirtualTimeline items={shown} layout="start" rowsAtEnd={rowsAtEnd} onAtEndChange={onLatestShown} />
		</MessagePictures>
	);
}
