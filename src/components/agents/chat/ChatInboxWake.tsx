import { Inbox } from "lucide-react";
import {
	NOTICE_LINE,
	NoticeDisclosure,
	NoticeSeparator,
	NoticeText,
} from "@/components/agents/chat/ChatNotice";
import { useInboxWake } from "@/components/agents/chat/useInboxWake";
import { messageLang, t } from "@/lib/i18n";
import {
	type InboxMessagePresentation,
	inboxWakeLabel,
} from "@/lib/interactions/inboxWakePresentation";
import type { InboxWakeV1 } from "@/lib/interactions/inboxWakeReads";

/** Who sent a message and its title, in what is left of one line. */
function MessageLine({ message }: { message: InboxMessagePresentation }) {
	return (
		<>
			{message.sender && (
				<span className="max-w-[50%] shrink-0 truncate">
					{t("agents.chat.inbox.from", { sender: message.sender })}
				</span>
			)}
			{message.sender && <NoticeSeparator />}
			<span lang={messageLang(message.title)} className="min-w-0 truncate">
				{message.title}
			</span>
		</>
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
	const glyph = (
		<Inbox aria-hidden="true" className="mr-0.5 size-3.5 shrink-0" />
	);
	const unnamed = count - messages.length;
	return (
		<div data-inbox-wake className="w-full text-[0.92em] text-muted-foreground">
			{!first ? (
				<p className={NOTICE_LINE}>
					{glyph}
					{inboxWakeLabel(count)}
				</p>
			) : count === 1 ? (
				<NoticeDisclosure
					disclosureKey={`inbox:${rowKey}`}
					line={
						<>
							{glyph}
							<span className="shrink-0">{t("agents.chat.inbox.label")}</span>
							<NoticeSeparator />
							<MessageLine message={first} />
						</>
					}
				>
					{first.text ? <NoticeText markdown={first.text} /> : null}
				</NoticeDisclosure>
			) : (
				<NoticeDisclosure
					disclosureKey={`inbox:${rowKey}`}
					line={
						<>
							{glyph}
							{inboxWakeLabel(count)}
						</>
					}
				>
					<ul className="mt-1 flex flex-col gap-1 border-l border-glass-hairline pl-3">
						{messages.map((message) => (
							<li key={message.key}>
								<NoticeDisclosure
									disclosureKey={`inbox:${rowKey}:${message.key}`}
									line={<MessageLine message={message} />}
								>
									{message.text ? <NoticeText markdown={message.text} /> : null}
								</NoticeDisclosure>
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
				</NoticeDisclosure>
			)}
		</div>
	);
}
