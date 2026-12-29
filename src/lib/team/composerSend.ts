// The send of a conversation's box: what Work's box and the team space's
// composer do when the person presses Send, and what the quick message box
// (#3098) asks the main window to do for them. One function, so one draft and
// one Send lock: the draft's `sending`, under the draft's own place.
import { type DraftPlace, draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { draftMentions } from "@/lib/team/mentionQuery";
import { messageQuote } from "@/lib/team/messageQuote";
import type { ConversationKey, TeamChannelsActions, TeamMessage, TeamOutcome } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** A post this device keeps until the host answers it. */
const NOT_SENT = "not_sent";

/** What one Send came to: `taken` by the host, or `kept` by this device to
 * send again once the host answers. */
export interface ComposerSent {
	taken: boolean;
	kept: boolean;
}

/** A kept post already has a line above the composer. Only a refusal
 * leaves the words or the suggested replies available to send again. */
export async function settlePost(send: () => Promise<TeamOutcome>) {
	const outcome = await settle(send);
	const kept = !outcome.taken && outcome.notice.reason === NOT_SENT;
	return { taken: outcome.taken, kept, notice: kept ? undefined : outcome.notice };
}

/** Sends the draft at `place` into `conversation`, unless it is on its way
 * already or holds nothing: then nothing is sent and nothing is returned.
 * While it goes, nothing changes it or sends it again (`sending`). A refused
 * post keeps its draft; one that went out, limited or not, clears it. So does
 * one that is kept: Send again would send the same words as another message.
 * A file added while it went stays. `ready` is waited for under the lock,
 * before the post: what the post needs to have read first. What goes is the
 * draft as it is once `ready` is done: a reply or a file taken away while it
 * waited stays away. */
export async function sendComposerDraft(
	place: DraftPlace,
	{
		conversation,
		threadRoot,
		messages,
		post,
		ready,
	}: {
		conversation: ConversationKey;
		threadRoot?: number;
		/** The conversation's messages as they are shown, for the message the
		 * draft replies to. */
		messages(): readonly TeamMessage[] | undefined;
		post: TeamChannelsActions["post"];
		ready?: () => Promise<void>;
	},
): Promise<ComposerSent | undefined> {
	const { change } = useComposerDrafts.getState();
	const draft = draftAt(useComposerDrafts.getState(), place);
	if (draft.sending) return undefined;
	if (!draft.body.trim() && draft.files.length === 0) return undefined;
	change(place, () => ({ sending: true }));
	if (ready) await ready();
	const { body, chosen, files, answers } = draftAt(useComposerDrafts.getState(), place);
	// The message replied to, while it is still there to be quoted: the box
	// shows no other.
	const quoted = answers && messageQuote(messages(), answers.seq);
	const replyTo = quoted?.is === "words" ? quoted.seq : undefined;
	const { taken, kept, notice } = await settlePost(() =>
		post(conversation, { body, mentions: draftMentions(body, chosen), files, answers: replyTo }, threadRoot),
	);
	const clears = taken || kept;
	change(place, (now) => ({
		sending: false,
		notice,
		...(clears
			? { body: "", chosen: [], files: now.files.filter((file) => !files.includes(file)), answers: undefined }
			: {}),
	}));
	return { taken, kept };
}
