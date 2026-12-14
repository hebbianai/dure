import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { transcriptMessageImages } from "@/lib/agents/chat/messageImages";
import type {
	AgentTranscriptEntryV1,
	ProviderTranscriptSource,
} from "../../../../cli/lib/agent-transcript.mjs";

type TranscriptMessage = Extract<AgentTranscriptEntryV1, { kind: "message" }>;

/** What one message of a provider transcript shows as: what neither the
 * person nor the agent said (`origin`) is its own kind of row. */
export function transcriptEntryBody(
	source: ProviderTranscriptSource,
	entry: TranscriptMessage,
	readHere: boolean,
): AgentTimelineRowV1["item"]["body"] {
	switch (entry.origin?.kind) {
		case "inbox_wake":
			return {
				type: "inbox_wake",
				agentId: source.agentId,
				reference: entry.origin.reference,
				messages: entry.origin.messages,
			};
		case "conversation_summary": {
			const { trigger, command } = entry.origin;
			return {
				type: "conversation_summary",
				markdown: entry.text,
				...(trigger ? { trigger } : {}),
				...(command ? { command } : {}),
			};
		}
	}
	const images = readHere
		? transcriptMessageImages(source, entry.attachments)
		: [];
	return {
		type: "message",
		role: entry.role,
		markdown: entry.text,
		...(images.length > 0 ? { images } : {}),
	};
}

/** The prompt a message's row answers in a terminal agent's turn: the turn's,
 * but none for a summary. The reader already took a typed /compact into its
 * summary, so its row stands for no prompt (`summarizedPrompt`), however many
 * share the turn's id. */
export function transcriptEntryPrompt(
	entry: TranscriptMessage,
	turnId: string | null,
): string | null {
	return entry.origin?.kind === "conversation_summary" ? null : turnId;
}

/** When the provider recorded a message, for the rows that show it; 0 for
 * the others, so that no duration is ever counted from one. */
export function transcriptEntryShownAtMs(
	entry: TranscriptMessage,
): number {
	return entry.origin?.kind === "conversation_summary"
		? Date.parse(entry.origin.recordedAt ?? "") || 0
		: 0;
}
