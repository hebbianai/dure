import { createContext, type ReactNode, useContext } from "react";
import { type AgentFileOpener, useAgentFileLinkOpener } from "@/components/agents/chat/useAgentFileLinkOpener";
import type { Agent } from "@/types";

const ChatFileLinksContext = createContext<AgentFileOpener | undefined>(
	undefined,
);

/** What opens the files this conversation's messages link; undefined where
 * they can't open. */
export function useChatFileLinks(): AgentFileOpener | undefined {
	return useContext(ChatFileLinksContext);
}

/** Words in the conversation that its agent didn't write, such as a child's
 * result. The files they link may be on another computer or in another
 * folder, so those links stay text. */
export function NoChatFileLinks({ children }: { children: ReactNode }) {
	return (
		<ChatFileLinksContext.Provider value={undefined}>
			{children}
		</ChatFileLinksContext.Provider>
	);
}

/** Lets the conversation inside it open the files `agent` links; none
 * where the app runs no agent for it. */
export function ChatFileLinks({
	agent,
	children,
}: {
	agent: Agent | undefined;
	children: ReactNode;
}) {
	return (
		<ChatFileLinksContext.Provider value={useAgentFileLinkOpener(agent)}>
			{children}
		</ChatFileLinksContext.Provider>
	);
}
