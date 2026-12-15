import { Bell, BellRing, X } from "lucide-react";
import {
	ChatSystemRow,
	ChatSystemSeparator,
	ChatSystemText,
} from "@/components/agents/chat/ChatSystemRow";
import { useNoticeChildName } from "@/components/agents/chat/useNoticeChildName";
import { IconButton } from "@/components/ui/icon-button";
import type { AgentNoticeV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	agentNoticeGroups,
	agentNoticeOutcomeKey,
	agentNoticeTone,
} from "@/lib/agents/chat/agentNotice";
import { t } from "@/lib/i18n";

/** What a notice says at a glance, in this app's words: the child and what
 * became of it, or how many need a look and what became of each. Nothing a
 * child wrote is part of it. */
function NoticeTitle({ notice }: { notice: AgentNoticeV1 }) {
	const groups = agentNoticeGroups(notice, useNoticeChildName());
	const phrases = groups.map(({ outcome, names }) => (
		<span key={outcome} className="min-w-0 truncate">
			{t(agentNoticeOutcomeKey(outcome), { name: names.join(", ") })}
		</span>
	));
	if (notice.parts.length === 1) return phrases[0];
	return (
		<>
			<span className="shrink-0">
				{t("agents.chat.notice.many", { count: notice.parts.length })}
			</span>
			{phrases.flatMap((phrase, index) => [
				<ChatSystemSeparator key={`separator-${index}`} />,
				phrase,
			])}
		</>
	);
}

/** The icon and colour of a notice: a filled bell when a child asks the
 * lead to act. */
function noticeLook(notice: AgentNoticeV1) {
	const attention = agentNoticeTone(notice) === "attention";
	return { attention, icon: attention ? BellRing : Bell };
}

/** Dure's notice the agent read: one muted line in the agent's turn, never
 * the person's bubble, which opens onto what the agent was told. */
export function ChatNotice({
	notice,
	markdown,
	rowKey,
}: {
	notice: AgentNoticeV1;
	markdown: string;
	rowKey: string;
}) {
	return (
		<ChatSystemRow
			data-dure-notice
			{...noticeLook(notice)}
			disclosureKey={`notice:${rowKey}`}
			line={<NoticeTitle notice={notice} />}
		>
			<ChatSystemText markdown={markdown} />
		</ChatSystemRow>
	);
}

/** Dure's notice waiting in the composer's queue: what it says, and only a
 * way to drop it. A person neither edits nor reorders it. */
export function QueuedNotice({
	notice,
	onDismiss,
}: {
	notice: AgentNoticeV1;
	onDismiss: () => void;
}) {
	const { attention, icon: Icon } = noticeLook(notice);
	return (
		<div
			data-dure-notice
			className="group/queued flex items-center gap-1 text-[0.92em] text-muted-foreground"
		>
			<Icon
				aria-hidden="true"
				className={`mr-0.5 size-3.5 shrink-0${attention ? " text-status-warn" : ""}`}
			/>
			<span className="flex min-w-0 flex-1 items-center gap-1">
				<NoticeTitle notice={notice} />
			</span>
			<IconButton
				title={t("agents.chat.notice.dismiss")}
				className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
				onClick={onDismiss}
			>
				<X aria-hidden="true" />
			</IconButton>
		</div>
	);
}
