import { chatDraftHasContent } from "@/lib/agents/chat/workMessageDraft";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { msSinceTyping } from "@/lib/ui/inputModality";
import { hasUnsentText } from "@/lib/ui/unsentText";
import { useStore } from "@/store";

/** A pause this long after the last key counts as having stopped typing. */
const TYPING_PAUSE_MS = 10_000;

/** Whether a restart now would cut this window's person off: they typed
 * within the last seconds, or this window holds words or files of theirs that
 * only its memory has. A terminal's text lives in its session, so it does not
 * count. An open file with unsaved edits says so itself when the restart is
 * prepared (`appRestartProtocol.ts`); those of a closed one are here. */
export function personIsWriting(): boolean {
	if (msSinceTyping(document) < TYPING_PAUSE_MS || hasUnsentText()) return true;
	const { chatDraftMoves, chatDrafts, diffComments, fileDrafts } =
		useStore.getState();
	return (
		Object.keys(fileDrafts).length > 0 ||
		Object.keys(chatDraftMoves).length > 0 ||
		Object.values(chatDrafts).some((drafts) =>
			Object.values(drafts).some(chatDraftHasContent),
		) ||
		Object.values(diffComments).some((comments) =>
			comments.some((comment) => !comment.sentAt),
		) ||
		[...useComposerDrafts.getState().drafts.values()].some(
			({ body, files, sending }) =>
				body.trim() !== "" || files.length > 0 || sending,
		)
	);
}
