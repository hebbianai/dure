/**
 * What the computer says of a message on its way to an agent, as the lines
 * under it, and Send again (#4416) at the end of a line that says the agent
 * never got it. It goes as a new message to that agent, with the same words
 * and files, under the name the desktop gives it too (`sentAgainAs`): however
 * often it is sent, and from whichever device, it arrives once.
 *
 * What became of a press is said here, under the button. The message box keeps
 * what the person has in it.
 */

import { AGENT_STEP, canSendAgain, DELIVERY_LIMIT_MENU, DELIVERY_WAITING, sentAgainAs, visibleReceipt } from "@/lib/team/deliveryWait";
import { isSentSecret, type PrincipalId, type TeamMessage, type TeamParty } from "@/lib/team/teamModel";
import { CLOCK, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import type { ComposerItem } from "./composerPictures";
import { element } from "./dom";
import { currentLanguage, t } from "./i18n";
import type { PersonalCommand } from "./personalCommands";
import type { createTalkFiles } from "./talkFiles";
import type { createTalkUploads } from "./talkUploads";
import { drawParts, partsAround, type TextPart } from "./textParts";

/** The computer's current delivery hold, without exposing an unknown token. */
const DELIVERY_TEXT: ReadonlyMap<string, string> = new Map([
	["agent.step", "talk.delivery.step"],
	["agent.approval", "talk.delivery.approval"],
	["agent.question", "talk.delivery.question"],
	["delivery.failed", "team.notDelivered.other"],
	["delivery.unconfirmed", "talk.delivery.unconfirmed"],
	// A first prompt its agent never got (#4363).
	["delivery.person_prompt", "team.notDelivered.personPrompt"],
	["delivery.agent_exited", "team.notDelivered.agentExited"],
	["delivery.write_failed", "team.notDelivered.writeFailed"],
]);

/** One line under a message: what it says, and the agent it offers to send the
 * message to again. */
export interface CaptionLine {
	readonly parts: readonly TextPart[];
	readonly again?: string;
}

/** One message's way to one agent, while its conversation's screen is up. */
interface Again {
	/** Changed in place, so a tap meets the button it began on. */
	readonly button: HTMLButtonElement;
	readonly note: HTMLElement;
	message: TeamMessage;
	/** Why the last press did not go, as locale keys. */
	why: readonly string[];
}

export interface TalkDeliveryOptions {
	/** Who the conversation is with, and what one it doesn't list is called. */
	readonly parties: readonly TeamParty[];
	readonly agentName: string;
	/** The person's message of this name stands in the conversation. */
	readonly stands: (clientId: string) => boolean;
	readonly conversation: string;
	/** Reads a message's files. None where no file goes from here. */
	readonly files: Pick<ReturnType<typeof createTalkFiles>, "copies"> | undefined;
	readonly uploads: ReturnType<typeof createTalkUploads>;
	/** The message is the person's, and the phone can post where it stands. */
	readonly mayWrite: (message: TeamMessage) => boolean;
	/** What became of a command: done, or why not (no reason: not sent). */
	readonly told: (command: PersonalCommand) => Promise<"done" | { readonly refused: string | undefined }>;
	/** The computer took the new message. */
	readonly went: (clientId: string, said: { readonly text: string; readonly items: readonly ComposerItem[] }) => void;
	/** Reads the conversation again. */
	readonly refresh: () => void;
	/** Why a post was not taken, as a locale key. */
	readonly refusedKey: (reason: string | undefined) => string;
	/** Why it did not go, in words. */
	readonly words: (key: string) => string;
	/** What a line says changed, and maybe its height. */
	readonly changed: () => void;
}

/** What stands under a message: delivery notes, receipt, clock, and whether it waits on an agent. */
export function messageCaption(options: {
	readonly lines: CaptionLine[];
	readonly message: TeamMessage;
	readonly last: boolean;
	readonly next?: TeamMessage;
	readonly isOther: boolean;
	readonly waitingAgent?: PrincipalId;
}): { readonly lines: readonly CaptionLine[]; readonly waiting: boolean } {
	const { lines, message, last, next, isOther, waitingAgent } = options;
	const status = visibleReceipt(message);
	const continues =
		next?.author === message.author &&
		next.deletedAtMs === undefined &&
		visibleReceipt(next) === status;
	const receipt =
		status !== undefined &&
		!isOther &&
		message.deletedAtMs === undefined &&
		!continues;
	const stamp: string[] = [];
	if (receipt) stamp.push(t(`talk.receipt.${status}`));
	if (last || receipt)
		stamp.push(formatMomentIn(currentLanguage(), "clock", CLOCK, message.createdAtMs));
	if (stamp.length > 0) lines.push({ parts: [{ text: stamp.join(" · ") }] });
	const waiting =
		waitingAgent !== undefined &&
		!isOther &&
		message.deletedAtMs === undefined &&
		!!message.notDelivered?.some(
			(hold) => hold.agent === waitingAgent && (hold.reason === DELIVERY_WAITING || hold.reason === DELIVERY_LIMIT_MENU),
		);
	return { lines, waiting };
}

export function createTalkDelivery(options: TalkDeliveryOptions) {
	const partyOf = (principal: PrincipalId) => options.parties.find((party) => party.principal === principal);
	const nameOf = (principal: PrincipalId) => partyOf(principal)?.name ?? options.agentName;
	const all = new Map<string, Again>();
	const going = new Set<Promise<void>>();

	function say(one: Again): void {
		const said = one.why.map(options.words).join(" ");
		if (one.note.textContent !== said) one.note.textContent = said;
	}

	/** Sends `message` once more as a new one, named `clientId`. Why it did not
	 * go, as locale keys. The person may have left: it goes all the same. */
	async function send(message: TeamMessage, clientId: string): Promise<readonly string[]> {
		const { conversation, files, uploads } = options;
		const read = files ? await files.copies(message, clientId) : { items: [] };
		if ("problem" in read) return read.problem;
		const { items } = read;
		const brought = await uploads.send(items, { signal: new AbortController().signal, onProgress: () => {} });
		if ("problem" in brought) return [brought.problem];
		const { attachments } = brought;
		const outcome = await options.told({
			do: "post",
			conversation,
			body: message.body,
			clientId,
			...(attachments.length > 0 ? { attachments } : {}),
		});
		if (outcome === "done") options.went(clientId, { text: message.body, items });
		else if (outcome.refused === "unknown_attachment") uploads.forget();
		options.refresh();
		return outcome === "done" ? [] : [options.refusedKey(outcome.refused)];
	}

	function press(one: Again, clientId: string): void {
		if (one.button.disabled) return;
		one.button.disabled = true;
		one.why = [];
		say(one);
		options.changed();
		const sent = send(one.message, clientId).catch(() => ["talk.refused.unsent"]).then((why) => {
			one.button.disabled = false;
			one.why = why;
			say(one);
			options.changed();
		});
		going.add(sent);
		void sent.finally(() => going.delete(sent));
	}

	/** Whether `message`, held for `reason`, may go again as the person's own
	 * words. A chosen answer and a secret stand once, and a phone's post can't
	 * quote: without its quote the message would say something else. What the
	 * agent's provider refused for good it would refuse again. */
	const offers = (message: TeamMessage, reason: string): boolean =>
		canSendAgain(reason) &&
		reason !== "delivery.failed" &&
		options.mayWrite(message) &&
		message.deletedAtMs === undefined &&
		!message.ask &&
		message.answers === undefined &&
		!isSentSecret(message) &&
		(options.files !== undefined || !message.attachments?.length);

	return {
		/** `compacting`: the agent that compacts its conversation now, so what
		 * waits for its next step waits for that. */
		lines: (message: TeamMessage, compacting?: PrincipalId): CaptionLine[] =>
			(message.notDelivered ?? [])
				// Where its words stand again, what became of them is said there.
				.filter(({ agent, reason }) => !canSendAgain(reason) || !options.stands(sentAgainAs(message, agent)))
				.map(({ agent, reason, untilMs }) => ({
					parts:
						reason === DELIVERY_LIMIT_MENU
							? [
									{
										text:
											untilMs !== undefined && untilMs > Date.now()
												? t("talk.delivery.limitMenuWithReset", {
														time: momentLabelIn(currentLanguage(), untilMs, Date.now()),
													})
												: t("talk.delivery.limitMenu"),
									},
								]
							: partsAround(
									reason === AGENT_STEP && agent === compacting
										? "talk.delivery.compacting"
										: DELIVERY_TEXT.get(reason) ?? "talk.delivery.other",
									"agent",
									nameOf(agent),
								),
					...(partyOf(agent) && offers(message, reason) ? { again: agent } : {}),
				})),
		/** A line under `message`, with the button after it where it goes again.
		 * The same button each time, named by its agent where there are several. */
		draw({ parts, again: agent }: CaptionLine, message: TeamMessage): HTMLElement {
			const line = element("span");
			line.append(...drawParts(parts));
			if (agent === undefined) return line;
			const clientId = sentAgainAs(message, agent);
			let one = all.get(clientId);
			if (!one) {
				const button = element("button", "chat__meta-action talk__again", t("team.notDelivered.sendAgain"));
				button.type = "button";
				const note = element("span", "talk__again-note");
				note.setAttribute("role", "status");
				const made: Again = { button, note, message, why: [] };
				button.addEventListener("click", () => press(made, clientId));
				all.set(clientId, made);
				one = made;
			}
			one.message = message;
			if (options.parties.length > 1) one.button.setAttribute("aria-label", `${t("team.notDelivered.sendAgain")} · ${nameOf(agent)}`);
			const missed = element("span", "talk__missed");
			missed.append(line, one.button, one.note);
			return missed;
		},
		/** The words may read differently now. */
		repaint: () => all.forEach(say),
		/** Settles once those on their way went, or didn't. None: none is. */
		pending: (): Promise<void> | undefined => (going.size > 0 ? Promise.all(going).then(() => undefined) : undefined),
	};
}
