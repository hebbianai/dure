import { FoldVertical } from "lucide-react";
import {
	ChatSystemRow,
	ChatSystemSeparator,
	ChatSystemText,
} from "@/components/agents/chat/ChatSystemRow";
import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { commandWithInstructions } from "../../../../cli/lib/contracts/conversation-summary.mjs";

/** Where the provider compacted the conversation: that it did, what had it do
 * so, and when. Behind the line is the summary the agent goes on from, when
 * the provider recorded one, below the person's command when that said what
 * to keep. */
export function ChatConversationSummary({
	summary: { markdown, trigger, command },
	recordedAtMs,
	rowKey,
}: {
	summary: Extract<AgentTimelineItemBodyV1, { type: "conversation_summary" }>;
	/** 0 when the provider recorded no time. */
	recordedAtMs: number;
	rowKey: string;
}) {
	const told = commandWithInstructions(command);
	return (
		<ChatSystemRow
			data-conversation-summary
			icon={FoldVertical}
			disclosureKey={`summary:${rowKey}`}
			line={
				<>
					<span className="min-w-0 truncate">
						{t(
							trigger === "auto"
								? "agents.chat.summary.automatic"
								: "agents.chat.summary.label",
						)}
					</span>
					{command && (
						<>
							<ChatSystemSeparator />
							<span className="min-w-0 truncate">
								{t("agents.chat.summary.typed")}
							</span>
						</>
					)}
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
			{markdown.trim() || told ? (
				<ChatSystemText markdown={markdown} command={told} />
			) : null}
		</ChatSystemRow>
	);
}
