import { Inbox } from "lucide-react";
import {
	ChatSystemLine,
	ChatSystemRow,
	ChatSystemSeparator,
	ChatSystemText,
} from "@/components/agents/chat/ChatSystemRow";
import { useInboxWake } from "@/components/agents/chat/useInboxWake";
import { messageLang, t } from "@/lib/i18n";
import {
	type InboxMessagePresentation,
	inboxWakeLabel,
} from "@/lib/interactions/inboxWakePresentation";
import type { InboxWakeV1 } from "@/lib/interactions/inboxWakeReads";

/** Who sent a message and its title, on one line. The sender is never cut:
 * the title gives way first, with the separator before it, and a sender
 * wider than the room the line has left wraps. */
function MessageLine({ message }: { message: InboxMessagePresentation }) {
	const title = (
		<span lang={messageLang(message.title)} className="min-w-0 truncate">
			{message.title}
		</span>
	);
	if (!message.sender) return title;
	return (
		<span className="grid min-w-0 grid-cols-[fit-content(100%)_minmax(0,1fr)] items-center gap-1">
			<span className="break-words" data-inbox-sender>
				{t("agents.chat.inbox.from", { sender: message.sender })}
			</span>
			<span className="flex min-w-0 items-center gap-1 overflow-hidden">
				<ChatSystemSeparator />
				{title}
			</span>
		</span>
	);
}

/** Dure telling the agent to read its inbox: one muted line with who wrote
 * and the message's title, or how many messages a digest stands for, which
 * opens onto the messages themselves. The prompt's own words are for the
 * agent and never show; a wake whose messages the backend cannot name says
 * only that one arrived. */
export function ChatInboxWake({
	agentId,
	wake,
	rowKey,
}: {
	agentId: string;
	wake: InboxWakeV1;
	rowKey: string;
}) {
	const { count, messages } = useInboxWake(agentId, wake);
	const [first] = messages;
	const unnamed = count - messages.length;
	const row = {
		"data-inbox-wake": true,
		icon: Inbox,
		disclosureKey: `inbox:${rowKey}`,
	};
	if (!first) return <ChatSystemRow {...row} line={inboxWakeLabel(count)} />;
	if (count === 1) {
		return (
			<ChatSystemRow
				{...row}
				line={
					<>
						<span className="shrink-0">{t("agents.chat.inbox.label")}</span>
						<ChatSystemSeparator />
						<MessageLine message={first} />
					</>
				}
			>
				{first.text ? <ChatSystemText markdown={first.text} /> : null}
			</ChatSystemRow>
		);
	}
	return (
		<ChatSystemRow {...row} line={inboxWakeLabel(count)}>
			<ul className="mt-1 flex flex-col gap-1 border-l border-glass-hairline pl-3">
				{messages.map((message) => (
					<li key={message.key}>
						<ChatSystemLine
							disclosureKey={`inbox:${rowKey}:${message.key}`}
							line={<MessageLine message={message} />}
						>
							{message.text ? <ChatSystemText markdown={message.text} /> : null}
						</ChatSystemLine>
					</li>
				))}
				{unnamed > 0 && (
					<li>
						{unnamed === 1
							? t("agents.chat.inbox.more.one")
							: t("agents.chat.inbox.more.other", { n: unnamed })}
					</li>
				)}
			</ul>
		</ChatSystemRow>
	);
}
