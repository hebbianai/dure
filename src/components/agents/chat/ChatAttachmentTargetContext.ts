import { createContext, useContext } from "react";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	type ChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";

/** Where a Chat conversation's attached files were saved, for the
 * transcript's messages: on this computer unless its surface says so. */
export const ChatAttachmentTargetContext = createContext<ChatAttachmentTarget>(
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
);

/** The Host a conversation's attached files went to, by name; undefined
 * when they are on this computer, where its messages read them back. */
export function useMessageFilesHost(): string | undefined {
	const target = useContext(ChatAttachmentTargetContext);
	return target.kind === "host" ? target.hostName : undefined;
}
