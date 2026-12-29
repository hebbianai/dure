import { CircleSlash } from "lucide-react";
import { Fragment, type ReactNode, useCallback, useEffect, useEffectEvent, useMemo, useState } from "react";
import {
	AgentChatVirtualTimeline,
	type ChatTimelineContent,
} from "@/components/agents/chat/AgentChatVirtualTimeline";
import { MessagePictures } from "@/components/agents/chat/MessagePictures";
import { teamPictures } from "@/components/team/TeamAttachments";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { TeamMilestoneRow } from "@/components/team/TeamMilestoneRow";
import { useWorkspaceSettings } from "@/components/team/useWorkspaceSettings";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { t } from "@/lib/i18n";
import { askedMessagePlace, askedMessageRow } from "@/lib/team/askedMessage";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ConversationKey, TeamNotice } from "@/lib/team/teamModel";
import { noticeText } from "@/lib/team/teamNotices";
import { dayLabel } from "@/lib/team/teamTime";
import type { TimelineRow } from "@/lib/team/timelineRows";
import { showToast } from "@/lib/toast";

/** How long the message the person went to stays marked. */
export const JUMP_MARK_MS = 1800;
/** How long a page of earlier messages may take before the timeline says it
 * is being read. */
export const EARLIER_QUIET_MS = 300;
/** Fewer rows than this may not fill the view. */
const FEW_ROWS = 10;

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
	messageLineHeight,
	groupedMessagePadding,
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
	messageLineHeight?: number;
	/** Extra space above a continuation, measured as part of the virtual row. */
	groupedMessagePadding?: number;
	/** Shown only while its message is among the rows, when it names one. */
	extra?: TimelineExtraRow;
}) {
	// "Today" becomes "Yesterday" at midnight without a new row.
	const dayStart = useLocalDayTick();
	const { snapshot, actions } = useTeamChannels();
	const { personalPage } = useWorkspaceSettings();
	const failureText = useEffectEvent((notice: TeamNotice) => noticeText(notice, personalPage));
	// The message the person asked to see (`goToMessage`). The timeline that
	// can bring it takes the request and sees it through: a thread once the
	// message is among its rows, a conversation once it holds messages. A
	// reply held for a thread is left to that thread.
	const messageJump = useChannelsView((state) => state.messageJump);
	const clearMessageJump = useChannelsView((state) => state.clearMessageJump);
	const earlier = !inThread && snapshot.earlier?.has(conversation) === true;
	const [going, setGoing] = useState<{
		conversation: ConversationKey;
		seq: number;
		token: number;
		focusStays: boolean;
	} | null>(null);
	const asked = messageJump?.conversation === conversation ? messageJump : undefined;
	const askedPlace = asked && askedMessagePlace(rows, asked.seq, earlier);
	const inAThread =
		asked !== undefined &&
		snapshot.messages.get(conversation)?.some((each) => each.seq === asked.seq && each.threadRoot !== undefined) === true;
	const takes = inThread ? askedPlace === "here" : askedPlace !== "unread" && !inAThread;
	useEffect(() => {
		if (!asked || !takes) return;
		setGoing({ conversation, seq: asked.seq, token: asked.id, focusStays: asked.focusStays });
		clearMessageJump(asked.id);
	}, [asked, takes, conversation, clearMessageJump]);
	// Among the rows it is brought on screen once, and marked for a moment.
	const wanted = going?.conversation === conversation ? going : undefined;
	const place = wanted && askedMessagePlace(rows, wanted.seq, earlier);
	const [marked, setMarked] = useState<{ key: string; seq: number; focus: boolean } | null>(null);
	const wantedRow = wanted && place === "here" ? askedMessageRow(rows, wanted.seq) : undefined;
	const showRow = useMemo(
		() => (wanted && wantedRow !== undefined ? { key: wantedRow, token: wanted.token } : undefined),
		[wanted, wantedRow],
	);
	useEffect(() => {
		if (!showRow || !wanted) return;
		setMarked({ key: showRow.key, seq: wanted.seq, focus: !wanted.focusStays });
		setGoing(null);
	}, [showRow, wanted]);
	// A click on what names a message never does nothing. One before the
	// first message held is read for, a page after a page, until it is among
	// the rows. One the conversation holds no longer is said to be gone, and
	// so is why the host gave no page.
	const [pagesRead, setPagesRead] = useState(0);
	useEffect(() => {
		if (!wanted || place === "here" || place === "unread") return;
		const end = (words: string) => {
			showToast(words);
			setGoing(null);
		};
		if (place === "gone") return end(t("team.message.notHere"));
		let current = true;
		void actions.showEarlier(conversation).then((outcome) => {
			if (!current) return;
			if (outcome.taken && outcome.came) setPagesRead((pages) => pages + 1);
			else end(outcome.taken ? t("team.message.notHere") : failureText(outcome.notice));
		});
		return () => {
			current = false;
		};
		// `pagesRead`: the page that came is followed by the one before it.
	}, [wanted, place, pagesRead, actions, conversation]);
	// Earlier messages are read as the person scrolls up to the first row
	// held: a page for each row they reach as the first, so a page that
	// leaves them there is followed by the one before it, and one that
	// could not be read is asked for again only when they come back.
	// A page that takes longer than a moment says so at the top until it
	// lands; one that comes at once shows nothing.
	const [startShown, setStartShown] = useState<string>();
	const [readingEarlier, setReadingEarlier] = useState(false);
	// Where most of what is held is folded, the rows may not fill the view,
	// and nobody can scroll up to the first. A page that folded whole left
	// the first row as it was, and is followed too.
	const shownRows = rows.filter((row) => row.kind === "message");
	const foldedCount = shownRows.reduce((all, { versions }) => all + (versions?.messages.length ?? 0), 0);
	const first = startShown ?? (foldedCount > 0 && shownRows.length < FEW_ROWS ? shownRows[0]?.key : undefined);
	const startOf = first === undefined ? undefined : `${first} ${foldedCount}`;
	useEffect(() => {
		if (startOf === undefined || !earlier) return;
		const slow = setTimeout(() => setReadingEarlier(true), EARLIER_QUIET_MS);
		void actions.showEarlier(conversation).then((outcome) => {
			clearTimeout(slow);
			setReadingEarlier(false);
			if (!outcome.taken) showToast(failureText(outcome.notice));
		});
		// Away from the start before then: nothing is said of it.
		return () => clearTimeout(slow);
	}, [startOf, earlier, actions, conversation]);
	// Its own effect: taking the request above ends that one, and would end
	// this timer with it.
	useEffect(() => {
		if (marked === null) return;
		const timer = setTimeout(() => setMarked(null), JUMP_MARK_MS);
		return () => clearTimeout(timer);
	}, [marked]);
	// The keyboard and a screen reader go on from the message too, unless
	// the person is writing. It is focused as its row comes to be, which for
	// a far one is after the scroll, and without a scroll of the browser's own.
	const focusMarked = useCallback((row: HTMLDivElement | null) => row?.focus({ preventScroll: true }), []);
	const messages = snapshot.messages.get(conversation);
	const lastSeq = messages?.[messages.length - 1]?.seq;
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
			const highlighted = marked?.key === row.key;
			return {
				key: row.key,
				// Keep an unsent selection or a reply in flight when the row scrolls away.
				keepMounted:
					(row.message.ask?.response !== undefined && row.message.ask.state === "open") ||
					(row.message.choices !== undefined && row.message.seq === lastSeq),
				content: (
					<div
						ref={highlighted && marked.focus ? focusMarked : undefined}
						tabIndex={-1}
						data-highlighted={highlighted ? "true" : undefined}
						style={{ lineHeight: messageLineHeight, paddingTop: row.grouped ? groupedMessagePadding : undefined }}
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
							versions={row.versions}
							newer={row.newer}
							asked={highlighted ? marked.seq : undefined}
							granted={granted}
							inThread={inThread}
							onOpenThread={onOpenThread}
						/>
					</div>
				),
			};
		});
	}, [conversation, rows, granted, inThread, onOpenThread, dayStart, marked, focusMarked, messageLineHeight, groupedMessagePadding, lastSeq]);
	// The lines before the first message stand above the list, not in it.
	// The list keeps the row at its top where it is when rows come before
	// it, and a day's line stays first when earlier messages of that day
	// are read: it would hold the top, and every message would move down.
	const lead = rows.findIndex((row) => row.kind !== "day" && row.kind !== "missing");
	const head = lead < 0 ? rows.length : lead;
	const shown = useMemo(() => {
		const listed = items.slice(head);
		if (!extra) return listed;
		const row = { key: extra.key, content: extra.content };
		if (extra.beforeSeq === undefined) return [...listed, row];
		// A message folded under its newer version is in that one's row.
		const before = askedMessageRow(rows, extra.beforeSeq);
		const at = rows.findIndex((each) => each.key === before) - head;
		return at < 0 ? listed : [...listed.slice(0, at), row, ...listed.slice(at)];
	}, [items, rows, extra, head]);
	const pictures = useMemo(
		() =>
			teamPictures(
				actions,
				conversation,
				rows.flatMap((row) => (row.kind === "message" ? [...(row.versions?.messages ?? []), row.message] : [])),
			),
		[actions, conversation, rows],
	);
	return (
		<MessagePictures pictures={pictures}>
			<AgentChatVirtualTimeline
				items={shown}
				header={
					(readingEarlier || head > 0) && (
						<>
							{readingEarlier && (
								<p
									role="status"
									data-slot="team-earlier-reading"
									className="m-0 py-1 text-center text-meta text-muted-foreground"
								>
									{t("common.loading")}
								</p>
							)}
							{items.slice(0, head).map((item) => (
								<Fragment key={item.key}>{item.content}</Fragment>
							))}
						</>
					)
				}
				layout="start"
				rowsAtEnd={rowsAtEnd}
				onAtEndChange={onLatestShown}
				onStartShown={setStartShown}
				showRow={showRow}
			/>
		</MessagePictures>
	);
}
