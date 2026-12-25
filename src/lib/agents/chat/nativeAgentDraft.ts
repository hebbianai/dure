import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import {
	type AgentChatDraft,
	CHAT_DRAFT_SEPARATOR,
} from "@/lib/agents/chat/agentChatDraftStoreSlice";

// What a native terminal Agent's composer sends for its draft, and what is
// left of the draft once the send is done with.

/** How a send ended: the Host took the prompt (`sent`), it may have been
 * written though no answer came (`unconfirmed`), or nothing was written
 * (`failed`). */
export type NativeAgentPromptSent = "sent" | "unconfirmed" | "failed";

/** The prompt a send writes: the draft's text as typed, then a reference to
 * each attached file where the session reads it, in the shared format
 * (buildPromptWithAttachments) the conversation shows as its files. */
export function nativeAgentPromptText(
	text: string,
	attachmentPaths: readonly string[],
): string {
	return attachmentPaths.length === 0
		? text
		: buildPromptWithAttachments(text, attachmentPaths);
}

/** The draft once a send that took `sent` from it is done with: the text
 * goes while it is still what was sent, and the files that were sent go.
 * Anything typed or attached since stays. A file counts by name and bytes,
 * so one read back from storage is still the file sent. */
export function nativeAgentDraftAfterSend(
	current: AgentChatDraft,
	sent: AgentChatDraft,
): AgentChatDraft {
	// Text another Agent's composer handed over meanwhile stands above it.
	const handedOver = CHAT_DRAFT_SEPARATOR + sent.text;
	return {
		text:
			current.text === sent.text
				? ""
				: sent.text !== "" && current.text.endsWith(handedOver)
					? current.text.slice(0, -handedOver.length)
					: current.text,
		attachments: current.attachments.filter(
			(file) =>
				!sent.attachments.some(
					(gone) =>
						gone.fileName === file.fileName && gone.dataB64 === file.dataB64,
				),
		),
	};
}
