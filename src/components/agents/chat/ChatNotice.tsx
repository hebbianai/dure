import { ArrowLeftRight, Bell, BellRing, Inbox, Info, X } from "lucide-react";
import { Fragment, type RefObject, useRef } from "react";
import {
	ChatSystemRow,
	ChatSystemSeparator,
	ChatSystemText,
} from "@/components/agents/chat/ChatSystemRow";
import { ChatGoOnByItself } from "@/components/agents/chat/ChatGoOnByItself";
import { ChatSenderLine } from "@/components/agents/chat/ChatSenderLine";
import { useNoticeChildName } from "@/components/agents/chat/useNoticeChildName";
import { IconButton } from "@/components/ui/icon-button";
import type {
	AgentAccountMoveNoticeV1,
	AgentChildResultsNoticeV1,
	AgentNoticeV1,
	AgentOtherNoticeV1,
	AgentPlainNoticeV1,
	AgentRemoteMessageNoticeV1,
} from "@/lib/agents/chat/agentConversationTypes";
import {
	agentNoticeGroups,
	agentNoticeOutcomeKey,
	agentNoticeTone,
} from "@/lib/agents/chat/agentNotice";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { listOf, t } from "@/lib/i18n";
import {
	framedMessagePreview,
	remoteQuote,
} from "@/lib/interactions/framedMessage";
import { remoteSenderName } from "@/lib/interactions/remoteSender";
import { useClipped } from "@/lib/ui/clipped";

/** What a notice says at a glance, in this app's words: the child and what
 * became of it, or how many need a look and what became of each. Nothing a
 * child wrote is part of it. It wraps between its phrases, each whole
 * where it fits, rather than cutting off what became of a child. */
function NoticeTitle({ notice }: { notice: AgentChildResultsNoticeV1 }) {
	const groups = agentNoticeGroups(notice, useNoticeChildName());
	const phrases = groups.map(({ outcome, names }) => ({
		key: outcome,
		phrase: t(agentNoticeOutcomeKey(outcome, names.length), {
			names: listOf(names),
		}),
	}));
	const said =
		notice.parts.length === 1
			? phrases
			: [
					{
						key: "many",
						phrase: t("agents.chat.notice.many", {
							count: notice.parts.length,
						}),
					},
					...phrases,
				];
	return (
		<span className="min-w-0 break-words">
			{said.map(({ key, phrase }, index) => (
				<Fragment key={key}>
					{index > 0 && " "}
					<span className="inline-block max-w-full">
						{phrase}
						{index < said.length - 1 && (
							<>
								{"\u00a0"}
								<ChatSystemSeparator />
							</>
						)}
					</span>
				</Fragment>
			))}
		</span>
	);
}

/** A message from an agent on another backend, in one line: who it is from,
 * named as the app names it (a relayed sender is a claim, quoted), and the
 * first line of what was written, never the frame the agent read. */
function RemoteMessageLine({
	notice,
	markdown,
	titleRef,
}: {
	notice: AgentRemoteMessageNoticeV1;
	markdown: string;
	titleRef?: RefObject<HTMLSpanElement | null>;
}) {
	const { sender } = notice;
	const from = sender.remote
		? remoteSenderName(sender.remote)
		: t("agents.heldPrompts.labelSender", { label: sender.label });
	return (
		<ChatSenderLine
			sender={t("agents.chat.notice.remoteMessage", { sender: from })}
			title={framedMessagePreview(markdown).title}
			titleRef={titleRef}
		/>
	);
}

/** What a notice of one sentence says: a move to another account, by why
 * its turn had stopped and never by an account's name (#2790), or to
 * another provider, which it names (#2857); what Dure asks or tells the
 * agent, by whether it still waits; and a kind this app doesn't know by the
 * backend's own sentence. */
function noticeSentence(
	notice: AgentAccountMoveNoticeV1 | AgentPlainNoticeV1 | AgentOtherNoticeV1,
	waiting: boolean,
) {
	if (notice.kind === "other") return notice.summary;
	if (notice.kind !== "account_move") {
		const copy = notice.kind === "lost_answer" ? "lostAnswer" : "cutTurn";
		return t(`agents.chat.notice.${copy}.${waiting ? "waiting" : "given"}`);
	}
	const limit = stoppedAtLimit(notice.stoppedBy);
	if (notice.provider) {
		return t(
			limit
				? "agents.chat.notice.providerMove.limit"
				: "agents.chat.notice.providerMove.other",
			{ provider: PROVIDERS[notice.provider].label },
		);
	}
	return t(
		limit
			? "agents.chat.notice.accountMove.limit"
			: "agents.chat.notice.accountMove.other",
	);
}

/** The icon and colour of a notice: a filled bell when a child asks the
 * lead to act, a message's inbox, and a move's switch. */
function noticeLook(notice: AgentNoticeV1) {
	switch (notice.kind) {
		case "remote_message":
			return { attention: false, icon: Inbox };
		case "account_move":
			return { attention: false, icon: ArrowLeftRight };
		case "lost_answer":
		case "cut_turn":
		case "other":
			return { attention: false, icon: Info };
	}
	const attention = agentNoticeTone(notice) === "attention";
	return { attention, icon: attention ? BellRing : Bell };
}

/** What a notice says at a glance. */
export function NoticeLine({
	notice,
	markdown,
	waiting = false,
	titleRef,
}: {
	notice: AgentNoticeV1;
	markdown: string;
	waiting?: boolean;
	titleRef?: RefObject<HTMLSpanElement | null>;
}) {
	switch (notice.kind) {
		case "remote_message":
			return (
				<RemoteMessageLine
					notice={notice}
					markdown={markdown}
					titleRef={titleRef}
				/>
			);
		case "child_results":
			return <NoticeTitle notice={notice} />;
		default:
			return (
				<span className="min-w-0 break-words">
					{noticeSentence(notice, waiting)}
				</span>
			);
	}
}

/** Dure's notice the agent read: one muted line in the agent's turn, never
 * the person's bubble, which opens onto what the agent was told. A message
 * from an agent on another backend keeps its line to one line, and opens
 * onto the whole of what that agent wrote, quoted as a wake's message is,
 * whenever its first line is cut or more follows it. */
export function ChatNotice({
	notice,
	markdown,
	rowKey,
}: {
	notice: AgentNoticeV1;
	markdown: string;
	rowKey: string;
}) {
	const message = notice.kind === "remote_message";
	const titleRef = useRef<HTMLSpanElement>(null);
	const cut = useClipped(titleRef, titleRef, message);
	const behind = !message
		? markdown
		: cut || framedMessagePreview(markdown).text
			? (remoteQuote(markdown)?.text ?? "")
			: "";
	const opened =
		message && !behind ? null : <ChatSystemText markdown={behind} />;
	const row = (
		<ChatSystemRow
			data-dure-notice={notice.kind}
			{...noticeLook(notice)}
			disclosureKey={`notice:${rowKey}`}
			line={
				<NoticeLine notice={notice} markdown={markdown} titleRef={titleRef} />
			}
		>
			{opened}
		</ChatSystemRow>
	);
	if (notice.kind !== "account_move" || !notice.provider) return row;
	return (
		<div className="w-full">
			{row}
			<div className="text-[0.92em] text-muted-foreground">
				<ChatGoOnByItself notice={notice} />
			</div>
		</div>
	);
}

/** Dure's notice waiting in the composer's queue: what it says, and only a
 * way to drop it, shown on hover and on keyboard focus. A person neither
 * edits nor reorders it. Every queued notice wears the queued notice's bell,
 * so a message waiting to reach the agent never looks delivered; a remote
 * message's way to drop it is the queue's own Remove. */
export function QueuedNotice({
	notice,
	preview,
	onDismiss,
}: {
	notice: AgentNoticeV1;
	/** The queued input's text, which a remote message's line quotes from. */
	preview: string;
	onDismiss: () => void;
}) {
	const message = notice.kind === "remote_message";
	const { attention, icon: Icon } = message
		? { attention: false, icon: Bell }
		: noticeLook(notice);
	return (
		<div
			data-dure-notice
			data-queued-notice={notice.kind}
			className="group/queued flex items-center gap-1 text-[0.92em] text-muted-foreground"
		>
			<Icon
				aria-hidden="true"
				className={`mr-0.5 size-3.5 shrink-0${attention ? " text-status-warn" : ""}`}
			/>
			<span className="min-w-0 flex-1">
				<NoticeLine notice={notice} markdown={preview} waiting />
			</span>
			<IconButton
				title={t(
					message ? "agents.chat.queuedRemove" : "agents.chat.notice.dismiss",
				)}
				className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
				onClick={onDismiss}
			>
				<X aria-hidden="true" />
			</IconButton>
		</div>
	);
}
