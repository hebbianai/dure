/** Optional replies under the last message. They send words, never an ask value. */
import type { suggestedReplyMessage } from "@/lib/team/teamModel";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";
import { UNSURE } from "./personalCommands";
import type { Answer } from "./personalKept";
import { createRequestPresses } from "./requestPress";
import { type Arrival, isSame, named, type Sending } from "./talkAnswer";
import { questionRefusal } from "./talkQuestion";

/** A post may finish before the next page shows it. A lost confirmation
 * keeps its name across visits, independently of the composer's draft. */
export interface SuggestionDraft {
	through?: number;
	denied?: boolean;
	refusal?: { seq: number; reason: string | undefined; unconfirmed?: Answer };
}

export function createTalkSuggestions(options: {
	draft?: SuggestionDraft;
	computer: string;
	offer: () => ReturnType<typeof suggestedReplyMessage>;
	newestSeq: () => number | undefined;
	answerId: () => string;
	check: (answer: Answer) => Promise<Arrival>;
	post: (one: Sending) => Promise<"done" | { readonly refused: string | undefined }>;
	changed: () => void;
}) {
	const draft = options.draft ?? {};
	const presses = createRequestPresses();
	let refreshes: (() => void)[] = [];
	let going: Promise<void> | undefined;
	const root = element("div", "talk__suggestions");
	const group = element("div", "agent-chat__options talk-question__options");
	group.setAttribute("role", "group");
	group.setAttribute("aria-label", t("team.message.suggestedReplies"));
	group.addEventListener("pointerdown", (event) => event.preventDefault());
	const note = element("p", "talk-question__note");
	note.setAttribute("role", "status");
	root.append(note);

	function current() {
		const offer = options.offer();
		return !draft.denied && offer && offer.seq > (draft.through ?? 0) ? offer : undefined;
	}

	async function send(seq: number, text: string) {
		const said = { text, items: [], replyTo: seq };
		const previous = draft.refusal?.seq === seq ? draft.refusal.unconfirmed : undefined;
		const again = isSame(previous, said) ? previous : undefined;
		if (previous && !again) {
			const result = await options.check(previous);
			if (result === "unknown") {
				draft.refusal = { seq, reason: undefined, unconfirmed: previous };
				return;
			}
			const offer = current();
			if (result === "arrived" || offer?.seq !== seq || !offer.choices.includes(text)) return;
		}
		const one = named(again?.clientId ?? options.answerId(), said);
		const outcome = await options.post(one);
		// The computer's capabilities may still be loading when a send ends.
		// Keep its name even if the buttons are temporarily absent.
		if (outcome !== "done" && seq > (draft.through ?? 0)) {
			draft.refusal = {
				seq, reason: outcome.refused,
				unconfirmed: UNSURE.has(outcome.refused) ? one.answer : again,
			};
		}
	}

	function buttonFor(key: string, seq: number, text: string) {
		const button = withMessageLang(element("button", "agent-chat__option talk-question__option", text), text);
		button.type = "button";
		const refresh = presses.wire(button, key, () => !!going, () => {
			const offer = current();
			if (!button.isConnected || offer?.seq !== seq || !offer.choices.includes(text)) return;
			// Park keyboard focus before disabling the button. A touch leaves
			// focus alone, including when the composer has the keyboard.
			const row = root.parentElement!;
			const focused = document.activeElement === button;
			if (focused) {
				row.tabIndex = -1;
				row.focus({ preventScroll: true });
			}
			going = send(seq, text).finally(() => {
				going = undefined;
				options.changed();
				if (focused && button.isConnected && document.activeElement === row) button.focus({ preventScroll: true });
			});
			options.changed();
		});
		refreshes.push(refresh);
		return button;
	}

	let drawn: string | undefined;
	return {
		pending: () => going,
		/** Any accepted post supersedes the offer it followed. */
		posted(seq: number, targeted: boolean) {
			if (targeted) draft.denied = false;
			draft.through = Math.max(seq, draft.through ?? 0);
			draft.refusal = undefined;
		},
		denied() {
			draft.denied = true;
			options.changed();
		},
		paint(list: HTMLElement) {
			const offer = current();
			// Only a tap here leaves a reason. The field reports its own denials.
			const refusal = draft.refusal;
			const denied = refusal?.reason === "computer.phone_not_allowed" && refusal.seq === options.newestSeq();
			const seq = offer?.seq ?? (denied ? refusal.seq : undefined);
			const row = seq !== undefined && list.querySelector<HTMLElement>(`:scope > [data-seq="${seq}"]`);
			const key = row && offer ? JSON.stringify([offer.seq, offer.choices]) : undefined;
			if (key !== drawn) {
				drawn = key;
				presses.place(key ? [key] : []);
				refreshes = [];
				if (key && offer) {
					group.replaceChildren(...offer.choices.map((text) => buttonFor(key, offer.seq, text)));
					root.prepend(group);
				} else group.remove();
			}
			if (!row) {
				root.remove();
				return;
			}
			for (const refresh of refreshes) refresh();
			const line = !going && refusal && refusal.seq === seq ? t(questionRefusal(refusal.reason), { computer: options.computer }) : "";
			if (note.textContent !== line) note.textContent = line;
			if (root.parentElement !== row) row.insertBefore(root, row.querySelector(":scope > .chat__meta"));
		},
	};
}
