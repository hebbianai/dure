import { createContext, type ReactNode, useContext } from "react";
import { useAgentFileLinkOpener } from "@/components/agents/chat/useAgentFileLinkOpener";
import type { FileLinkOpener } from "@/components/common/SafeMarkdown";
import type { Agent } from "@/types";

const ChatFileLinksContext = createContext<FileLinkOpener | undefined>(
	undefined,
);

/** What opens the files this conversation's messages link; undefined where
 * they can't open. */
export function useChatFileLinks(): FileLinkOpener | undefined {
	return useContext(ChatFileLinksContext);
}

/** Lets the conversation inside it open the files `agent` links. */
export function ChatFileLinks({
	agent,
	children,
}: {
	agent: Agent;
	children: ReactNode;
}) {
	return (
		<ChatFileLinksContext.Provider value={useAgentFileLinkOpener(agent)}>
			{children}
		</ChatFileLinksContext.Provider>
	);
}
