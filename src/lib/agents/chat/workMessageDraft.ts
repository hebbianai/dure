// A message the person sent an Agent in Work, taken back from the Agent's
// queue into its Chat composer (#3583). The composer shows the person's words
// and files; what Dure writes around them for the Agent stays in the draft and
// is written around the edited words when they are sent.
import type { PromptAttachmentReference } from "../../../../cli/lib/contracts/prompt-attachments.mjs";
import {
	buildPromptWithAttachments,
	isShownImageFile,
	openWorkMessage,
	splitPromptAttachments,
	withoutCutNotice,
	writeWorkMessage,
} from "@/lib/agents/attachmentPrompt";
import type { AgentChatDraft, ChatDraftWorkMessage } from "./agentChatDraftTypes";

/** The ID the backend gives the input of a Work message (`mention_ids`). */
const WORK_INPUT_ID = /^team-mention-[^-]+/;

export function isWorkInputId(clientMessageId: string): boolean {
	return WORK_INPUT_ID.test(clientMessageId);
}

/** What the ID of an edited Work message starts with. The backend finds the
 * message an answer belongs to by it (`dure_app::is_edited_input_of`). */
export function editedInputIdScope(clientMessageId: string): string | undefined {
	const original = WORK_INPUT_ID.exec(clientMessageId)?.[0];
	return original && `${original}-edited`;
}

/** The files a draft's Work message came with, already on the Agent's computer. */
export function workDraftFiles(
	draft: Pick<AgentChatDraft, "workMessage">,
): readonly PromptAttachmentReference[] {
	if (!draft.workMessage) return [];
	return openWorkMessage(draft.workMessage.input)?.attachments ?? [];
}

/** A Work message stays a draft while its words are deleted, so new words
 * still go back to Work. */
export function chatDraftIsEmpty(draft: AgentChatDraft): boolean {
	return !draft.text && draft.attachments.length === 0 && !draft.workMessage;
}

/** Whether a draft says anything: words or files, also a Work message's file
 * that is not on the Agent's computer. */
export function chatDraftHasContent(draft: AgentChatDraft): boolean {
	if (draft.text.trim() || draft.attachments.length > 0) return true;
	const work = draft.workMessage && openWorkMessage(draft.workMessage.input);
	return !!work && work.attachments.length + work.missing.length > 0;
}

/** `draft` with a queued or unconfirmed input taken back into it. A Work
 * message goes back to its own conversation, so it shares a draft with nothing
 * else: undefined when that would mix them. A message Dure had queued again
 * inside its notice of a cut turn comes back alone: the notice's words were
 * the Agent's. The messages of one notice come back as their words, a blank
 * line between two. */
export function draftWithInput(
	draft: AgentChatDraft,
	queued: string,
	clientMessageId: string,
	joined: (current: string, input: string) => string,
): AgentChatDraft | undefined {
	const input = withoutCutNotice(queued);
	const work = openWorkMessage(input);
	if (work)
		return chatDraftIsEmpty(draft)
			? {
					text: work.words,
					attachments: [],
					workMessage: { clientMessageId, input },
				}
			: undefined;
	if (draft.workMessage) return undefined;
	return {
		...draft,
		text: draft.text ? withFilesAsSent(joined(draft.text, input)) : input,
	};
}

/** `text` with the files its last lines name in the order a send writes
 * them: pictures first. Two messages joined into one draft can end in a
 * picture's line below another file's, of which a reader that knows one of
 * the two words takes a part (#3634). Only those lines are written again;
 * the words above them stay as typed, and so does a text whose lines already
 * stand that way. */
function withFilesAsSent(text: string): string {
	const { attachments } = splitPromptAttachments(text);
	const pictures = attachments.map(({ fileName }) => isShownImageFile(fileName));
	const firstOther = pictures.indexOf(false);
	if (firstOther < 0 || pictures.lastIndexOf(true) < firstOther) return text;
	const above = text.split("\n").slice(0, -attachments.length);
	const lines = buildPromptWithAttachments(
		"",
		attachments.map(({ path }) => path),
	);
	return [...above, lines].join("\n");
}

/** The text the Agent is given for the edited Work message: `words`, the
 * files it still has, then the ones saved at `added`. */
export function editedWorkInput(
	{ input }: ChatDraftWorkMessage,
	words: string,
	added: readonly string[] = [],
	removed?: string,
): string {
	const work = openWorkMessage(input);
	if (!work) return buildPromptWithAttachments(words, added);
	const kept = work.attachments
		.map(({ path }) => path)
		.filter((path) => path !== removed);
	return writeWorkMessage({ ...work, words, paths: [...kept, ...added] });
}

/** `draft` without one of the files its Work message came with. */
export function withoutWorkFile(draft: AgentChatDraft, path: string): AgentChatDraft {
	const { workMessage } = draft;
	if (!workMessage) return draft;
	return {
		...draft,
		workMessage: {
			...workMessage,
			input: editedWorkInput(workMessage, draft.text, [], path),
		},
	};
}

/** A draft's text for another Agent's composer, where the Work message has no
 * conversation: its files are named as attached files are. */
export function handedOverDraftText(draft: AgentChatDraft): string {
	const paths = workDraftFiles(draft).map(({ path }) => path);
	return paths.length > 0
		? buildPromptWithAttachments(draft.text, paths)
		: draft.text;
}
