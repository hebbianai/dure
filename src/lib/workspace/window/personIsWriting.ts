import { chatDraftHasContent } from "@/lib/agents/chat/workMessageDraft";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { isTerminalInput } from "@/lib/terminal/interaction/terminalInputMarker";
import { msSinceTyping } from "@/lib/ui/inputModality";
import { useStore } from "@/store";

/** A pause this long after the last key counts as having stopped typing. */
const TYPING_PAUSE_MS = 10_000;

/** Whether a restart now would cut this window's person off: they typed
 * within the last seconds, or a message box holds words or files that only
 * this window's memory has. Editor drafts are saved before a restart, and a
 * terminal's text lives in its session, so neither counts. */
export function personIsWriting(): boolean {
	if (msSinceTyping(document) < TYPING_PAUSE_MS) return true;
	const chats = Object.values(useStore.getState().chatDrafts);
	if (chats.some((drafts) => Object.values(drafts).some(chatDraftHasContent)))
		return true;
	const messages = [...useComposerDrafts.getState().drafts.values()];
	if (
		messages.some(
			({ body, files, sending }) =>
				body.trim() !== "" || files.length > 0 || sending,
		)
	)
		return true;
	// Every other box keeps its words in the field: feedback, a commit message,
	// an issue comment.
	return [...document.querySelectorAll("textarea")].some(
		(field) =>
			!field.disabled &&
			!field.readOnly &&
			!isTerminalInput(field) &&
			field.value.trim() !== "",
	);
}
