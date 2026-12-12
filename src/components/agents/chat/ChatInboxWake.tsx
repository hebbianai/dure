import { Inbox } from "lucide-react";
import type { ReactNode } from "react";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { useInboxWake } from "@/components/agents/chat/useInboxWake";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { messageLang, t } from "@/lib/i18n";
import type { InboxMessagePresentation } from "@/lib/interactions/inboxWakePresentation";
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
			{message.sender && <Separator />}
			<span lang={messageLang(message.title)} className="min-w-0 truncate">
				{message.title}
			</span>
		</>
	);
}

function Separator() {
	return <span aria-hidden="true">·</span>;
}

function MessageText({ message }: { message: InboxMessagePresentation }) {
	return (
		<div
			data-selectable
			lang={messageLang(message.text)}
			className="mt-1 border-l border-glass-hairline pl-3 text-muted-foreground"
		>
			<ChatMarkdown markdown={message.text} />
		</div>
	);
}

const LINE = "flex items-center gap-1";

/** A line that opens onto what is behind it, or just the line when nothing
 * is. */
function InboxDisclosure({
	disclosureKey,
	line,
	children,
}: {
	disclosureKey: string;
	line: ReactNode;
	children?: ReactNode;
}) {
	if (!children) return <p className={LINE}>{line}</p>;
	return (
		<ChatDisclosure disclosureKey={disclosureKey} className="w-full">
			{(expanded) => (
				<>
					<summary
						className={`${LINE} cursor-pointer select-none hover:text-foreground/75`}
					>
						{line}
						<DisclosureChevron className="[details[open]>summary>&]:rotate-90" />
					</summary>
					{expanded && children}
				</>
			)}
		</ChatDisclosure>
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
				<p className={LINE}>
					{glyph}
					{count === 1
						? t("agents.chat.inbox.message")
						: t("agents.chat.inbox.digest", { n: count })}
				</p>
			) : count === 1 ? (
				<InboxDisclosure
					disclosureKey={`inbox:${rowKey}`}
					line={
						<>
							{glyph}
							<span className="shrink-0">{t("agents.chat.inbox.label")}</span>
							<Separator />
							<MessageLine message={first} />
						</>
					}
				>
					{first.text ? <MessageText message={first} /> : null}
				</InboxDisclosure>
			) : (
				<InboxDisclosure
					disclosureKey={`inbox:${rowKey}`}
					line={
						<>
							{glyph}
							{t("agents.chat.inbox.digest", { n: count })}
						</>
					}
				>
					<ul className="mt-1 flex flex-col gap-1 border-l border-glass-hairline pl-3">
						{messages.map((message) => (
							<li key={message.key}>
								<InboxDisclosure
									disclosureKey={`inbox:${rowKey}:${message.key}`}
									line={<MessageLine message={message} />}
								>
									{message.text ? <MessageText message={message} /> : null}
								</InboxDisclosure>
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
				</InboxDisclosure>
			)}
		</div>
	);
}
