// The send of the box that writes to an agent first (#3111): what Work's
// box does when the person presses Send, and what the quick message box
// (#3098) asks the main window to do for them. One function, so one draft and
// one Send lock: the draft's `sending`, under the draft's own place.
import { type DraftPlace, draftAt, useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { writeFirst } from "@/lib/work/writeFirst";
import { currentWorkTerminal, type TerminalAgent, writeWorkTerminal } from "@/lib/work/writeWorkTerminal";
import type { ComposerSent } from "@/lib/team/composerSend";

export { writeFirstPlace };

/** A post the person's device keeps and sends again: it goes from the box,
 * as one sent does, and its conversation shows once it is in. */
export const NOT_SENT = "not_sent";

/** Sends the draft at `place` as the first words to `to`, unless it is on
 * its way already or holds no words or files: then nothing is sent and nothing is
 * returned. A refused first send keeps its words, with why; one taken or kept
 * clears them. */
export async function sendWriteFirstDraft(
	place: DraftPlace,
	to: { profile: string; agentId: string; resume?: { agent: TerminalAgent; panelId?: string } },
	list: Pick<DirectConversations, "openWith" | "workspaceOf"> = directConversations(),
): Promise<ComposerSent | undefined> {
	const { change } = useComposerDrafts.getState();
	const { body, files, sending } = draftAt(useComposerDrafts.getState(), place);
	if (sending || (!body.trim() && files.length === 0)) return undefined;
	change(place, () => ({ sending: true, notice: undefined }));
	const terminal = to.resume?.agent ?? currentWorkTerminal(to);
	const outcome = terminal
		? await writeWorkTerminal(terminal, body, files, to.resume)
		: await writeFirst(list, to, body, crypto.randomUUID(), files);
	const kept = !outcome.taken && outcome.notice.reason === NOT_SENT;
	change(place, (now) => ({
		sending: false,
		notice: outcome.taken ? undefined : outcome.notice,
		...(outcome.taken || kept ? {
			body: now.body === body ? "" : now.body,
			files: now.files.filter((file) => !files.includes(file)),
		} : {}),
	}));
	return { taken: outcome.taken, kept };
}
