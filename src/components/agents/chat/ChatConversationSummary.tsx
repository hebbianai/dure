import { FoldVertical } from "lucide-react";
import {
	ChatSystemRow,
	ChatSystemSeparator,
	ChatSystemText,
} from "@/components/agents/chat/ChatSystemRow";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";

/** Where the provider compacted the conversation: that it did, when, and
 * behind the line the summary the agent goes on from, when the provider
 * recorded one. */
export function ChatConversationSummary({
	markdown,
	recordedAtMs,
	rowKey,
}: {
	markdown: string;
	/** 0 when the provider recorded no time. */
	recordedAtMs: number;
	rowKey: string;
}) {
	return (
		<ChatSystemRow
			data-conversation-summary
			icon={FoldVertical}
			disclosureKey={`summary:${rowKey}`}
			line={
				<>
					<span className="min-w-0 truncate">
						{t("agents.chat.conversationSummarized")}
					</span>
					{recordedAtMs > 0 && (
						<>
							<ChatSystemSeparator />
							<time
								dateTime={new Date(recordedAtMs).toISOString()}
								className="shrink-0"
							>
								{momentLabel(recordedAtMs, Date.now())}
							</time>
						</>
					)}
				</>
			}
		>
			{markdown.trim() ? <ChatSystemText markdown={markdown} /> : null}
		</ChatSystemRow>
	);
}
