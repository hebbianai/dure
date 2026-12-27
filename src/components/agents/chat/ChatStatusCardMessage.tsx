import type { ReactNode } from "react";
import { StatusCardMessage } from "@/components/common/StatusCardMessage";
import { useChatRestingSince } from "@/components/agents/chat/useChatRestingSince";
import { Button } from "@/components/ui/button";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { chatCardMessage } from "@/lib/agents/chat/chatCardMessage";

/** The status card's message for a Chat pane; `fallback` while the
 * conversation is there. */
export function ChatStatusCardMessage({
	session,
	locked,
	fallback,
}: {
	session: AgentChatSessionView;
	/** The pane is replacing the runtime; nothing else may start one. */
	locked: boolean;
	fallback: ReactNode;
}) {
	const message = chatCardMessage(session, useChatRestingSince(session));
	if (!message) return fallback;
	const { text, action } = message;
	return (
		<StatusCardMessage
			text={text}
			actions={
				action && (
					<Button
						size="xs"
						wrap
						disabled={locked}
						onClick={() =>
							void Promise.resolve(session[action.run]()).catch(() => {})
						}
					>
						{action.label}
					</Button>
				)
			}
		/>
	);
}
