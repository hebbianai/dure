import { ChatSystemSeparator } from "@/components/agents/chat/ChatSystemRow";
import { messageLang } from "@/lib/i18n";

/** Who sent something, and its title, on one line of a system row. The
 * sender is never cut: the title gives way first, with the separator before
 * it, and a sender wider than the room the line has left wraps. */
export function ChatSenderLine({
	sender,
	title,
}: {
	/** The whole phrase, such as "from claude-3 on build-box". */
	sender?: string;
	title: string;
}) {
	const shown = (
		<span lang={messageLang(title)} className="min-w-0 truncate">
			{title}
		</span>
	);
	if (!sender) return shown;
	return (
		<span className="grid min-w-0 grid-cols-[fit-content(100%)_minmax(0,1fr)] items-center gap-1">
			<span className="break-words" data-inbox-sender>
				{sender}
			</span>
			{title && (
				<span className="flex min-w-0 items-center gap-1 overflow-hidden">
					<ChatSystemSeparator />
					{shown}
				</span>
			)}
		</span>
	);
}
