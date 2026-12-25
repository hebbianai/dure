import {
	isShownImageFile,
	splitPromptAttachments,
	withoutCutNotice,
} from "@/lib/agents/attachmentPrompt";
import {
	imageTokenNumbers,
	withoutImageTokens,
} from "@/lib/agents/chat/imagePresentation";
import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import { t } from "@/lib/i18n";
import { sanitizeSessionTitle } from "@/lib/sessions/sessionTitle";
import type {
	InboxWakeOriginV1,
	ProviderConversationTranscriptV1,
} from "../../../cli/lib/agent-transcript.mjs";

const MAX_LINE_LENGTH = 200;

/** A prompt's own words: without the header `dure send` put ahead of them,
 * which a conversation shows apart, and without the images the person
 * attached (the composer's file references and Claude Code's `[Image #N]`
 * tokens). A line has no image record to check a token against, and Claude
 * Code writes one only for an image it attached, so every token leaves. A
 * prompt that was only images says how many; one of only other files names
 * them. A message Dure gave its agent again inside its notice of a cut turn
 * reads as it did at first. */
export function promptWords(prompt: string): string {
	const written = withoutCutNotice(prompt);
	const { body, attachments } = splitPromptAttachments(
		splitDureSendHeader(written)?.body ?? written,
	);
	const pasted = imageTokenNumbers(body);
	const text = withoutImageTokens(body, pasted).trim();
	if (text) return text;
	const images =
		pasted.size +
		attachments.filter(({ fileName }) => isShownImageFile(fileName)).length;
	if (images === 0)
		return attachments.map(({ fileName }) => fileName).join(", ");
	return images === 1
		? t("agents.chat.image.label")
		: t("agents.chat.image.count", { count: images });
}

/** What an agent was told, on the one line every list of agents shows it on
 * (a row's "Asked:", the phone's details). Empty for a prompt that says
 * nothing to a person, such as a task notification. Read where a prompt
 * arrives, before its lines are joined. */
export function promptLine(prompt: string): string {
	return sanitizeSessionTitle(promptWords(prompt)).slice(0, MAX_LINE_LENGTH);
}

/** The last thing an agent was told: a prompt's line, or the inbox wake Dure
 * typed, whose words are in the message it names (`inboxWakeLine`). */
export type LastPrompt =
	| { readonly kind: "line"; readonly line: string }
	| { readonly kind: "inbox_wake"; readonly wake: InboxWakeOriginV1 };

/** The newest of `prompts`, oldest first, that says something. */
export function lastPrompt(
	prompts: ProviderConversationTranscriptV1["entries"],
): LastPrompt | undefined {
	for (const { text, origin } of [...prompts].reverse()) {
		if (origin?.kind === "inbox_wake") return { kind: origin.kind, wake: origin };
		if (origin) continue;
		const line = promptLine(text);
		if (line) return { kind: "line", line };
	}
	return undefined;
}
