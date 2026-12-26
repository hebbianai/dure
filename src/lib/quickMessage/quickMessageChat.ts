// What a Chat agent's composer says to the quick message box (#3098). The
// main window runs that composer's own send for the box with nothing drawn
// (QuickMessageChatSender.tsx); the box has no transcript, no request card
// and none of the pane's controls, so what the composer shows around its
// field is said here as the one line the box has. Whether Send is open is
// the composer's own gate (`chatComposerGate`), read and never decided here.
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentChatSessionSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import type { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { t } from "@/lib/i18n";
import type { QuickPromptPort } from "@/lib/quickMessage/quickMessagePrompt";

/** The composer, as the box's sender reads it at one render. */
export interface QuickChatComposer {
	/** Whether the composer's Send is open, by the composer's own rules. */
	send: ReturnType<typeof chatComposerGate>["send"];
	/** The session every surface of the conversation reads. */
	phase: AgentChatSessionSnapshot["phase"];
	reconnecting: boolean;
	/** The session has read the conversation. */
	read: boolean;
	/** Why the conversation could not be loaded, where the session says. */
	error?: string;
	/** What the session says of a send it could not confirm. */
	actionError?: AgentChatSessionSnapshot["actionError"];
	/** This sender has said, since it stands, whether the composer takes a
	 * message. */
	said: boolean;
	/** This computer's backend is updating its data, which the session waits
	 * for. */
	updatingData: boolean;
	/** Where to look for the thread of a cloud conversation that lost it. */
	lostThreadIn?: string;
	/** The Host the files of a send on its way are uploading to. */
	uploadingHost?: string;
	/** A send the provider's exit left unconfirmed is due back in the draft,
	 * or on its way there. */
	exitedSendReturning: boolean;
	/** The backend refused a message for the ended Chat: only a Resume, in
	 * Dure, starts it. */
	exitedSendRefused: boolean;
	/** What the agent waits for the person to answer, in the words of its
	 * card (`pendingRequestLine`). */
	waitsFor?: string;
	/** The one of Dure's own commands the draft names, as typed, and the
	 * draft's words that name it. */
	command?: { named: string; words: string };
	/** The draft is a message the person sent in Work, taken back from the
	 * agent's queue to be edited: sent, it goes back to Work as that message. */
	editsWorkMessage?: boolean;
}

/** What the port says of Send: `held` while the composer takes no message,
 * with its words; `inDure`, the line of what only Dure can do; `sending`. */
type QuickChatSays = Pick<
	QuickPromptPort,
	"held" | "heldForWords" | "unread" | "inDure" | "inDurePane" | "sending"
>;

/** Send is off for now, and the composer has no words for it here. A draft
 * on its way between windows is such a state: the host says that, in the
 * same words for every kind of composer, with the box's field read-only
 * (quickMessageHost.ts, `view`). */
const HELD: QuickChatSays = { held: "", sending: false };

/** Send is off until Dure has acted: `words` say what, beside the button
 * that opens Dure on the agent. */
const dureActs = (words: string): QuickChatSays => ({ ...HELD, inDure: words });

/** A session that is not connected to the conversation. Its first reading,
 * before this sender has said anything, says nothing yet: a Send asked for
 * in that moment waits for it in the host, as the box comes up. After that
 * it says what the conversation's own view says of each. A load that failed
 * with no retry on its way is Dure's to retry. */
function notReady(composer: QuickChatComposer): QuickChatSays {
	const { phase, reconnecting, read } = composer;
	if (!read && composer.updatingData) return { held: t("common.backend.updatingData"), sending: false };
	if (phase === "error" && !reconnecting) return dureActs(composer.error ?? t("agents.chat.loadFailed"));
	if (read || phase === "error") return { held: t("agents.chat.reconnecting"), sending: false };
	if (!composer.said) return { ...HELD, unread: true };
	return { held: t("agents.chat.connecting"), sending: false };
}

/** What the composer says to the box now. A rule that closes Send for now
 * keeps the draft and says so in the composer's words, and Send comes back
 * by itself. Where only Dure can act (the conversation did not load, a send
 * is kept unconfirmed) Send is off with that line and the way to Dure. A Chat
 * that ended leaves Send on: what is sent starts it, and where the backend
 * refused that, the line leads to its Resume. An approval or a question the
 * agent waits on leaves Send on: the session steers or queues what is sent
 * meanwhile. */
export function quickChatSays(composer: QuickChatComposer): QuickChatSays {
	const { send } = composer;
	const reason = send.kind === "closed" ? send.reason : undefined;
	switch (reason) {
		case "disabled":
			return composer.lostThreadIn === undefined
				? HELD
				: { held: t("work.cloud.notResumable", { provider: composer.lostThreadIn }), sending: false };
		case "draftMoving":
			return HELD;
		case "replacing":
		case "switching":
			return { held: t("agents.chat.switching"), sending: false };
		case "submitting":
			return {
				held:
					composer.uploadingHost === undefined
						? t("agents.nativeChat.reason.sending")
						: t("agents.chat.attachmentUploading", { host: composer.uploadingHost }),
				sending: true,
			};
		case "sessionNotReady":
			return notReady(composer);
		case "sending":
			// The session is busy returning the send an exit left unconfirmed.
			if (composer.exitedSendReturning) return HELD;
			return { held: t("agents.nativeChat.reason.sending"), sending: true };
		case "unconfirmed":
			if (composer.exitedSendReturning) return HELD;
			return dureActs(
				composer.actionError === undefined
					? t("ipc.agentConversation.deliveryUnconfirmed")
					: presentActionError(composer.actionError).message,
			);
	}
	// Send is open, or closed only for an empty draft, which the box sees
	// itself. One of Dure's own commands runs on the agent's pane alone: the
	// way to Dure leads there, not to Work's column, which runs neither. It
	// is held for those words only: other words are a message again.
	if (composer.command !== undefined) {
		return {
			...dureActs(t("app.quickMessage.commandInDure", { command: composer.command.named })),
			heldForWords: composer.command.words,
			inDurePane: true,
		};
	}
	// A refused message comes first, then what the agent waits on. Then what
	// the composer heads a message of Work's with while it is edited: the box
	// shows its words, and Dure the rest of it (its files, and the way to drop
	// it).
	const inDure =
		(composer.exitedSendRefused ? t("agents.chat.providerExited") : undefined) ||
		composer.waitsFor ||
		(composer.editsWorkMessage ? t("agents.chat.editingWorkMessage") : undefined);
	return { sending: false, ...(inDure ? { inDure } : {}) };
}
