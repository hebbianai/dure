import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";

// What a native terminal Agent's composer sends for its draft, and what is
// left of the draft once the send is done with.

/** The prompt a send writes: the draft's text as typed, then a reference to
 * each attached file where the session reads it, in the shared format
 * (buildPromptWithAttachments) the conversation shows as images. */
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
	return {
		text: current.text === sent.text ? "" : current.text,
		attachments: current.attachments.filter(
			(file) =>
				!sent.attachments.some(
					(gone) =>
						gone.fileName === file.fileName && gone.dataB64 === file.dataB64,
				),
		),
	};
}
