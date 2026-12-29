/** Optional replies under the last message. They send words, never an ask value. */
import type { suggestedReplyMessage } from "@/lib/team/teamModel";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";
import { UNSURE } from "./personalCommands";
import type { Answer } from "./personalKept";
import { type Arrival, isSame, named, refusedKey, type Sending, UNREACHABLE } from "./talkAnswer";

/** A post may finish before the next page shows it. A lost confirmation
 * keeps its name across visits, independently of the composer's draft. */
export interface SuggestionDraft {
	through?: number;
	denied?: boolean;
	refusal?: { seq: number; why: string; unconfirmed?: Answer };
}

export function createTalkSuggestions(options: {
	draft?: SuggestionDraft;
	offer: () => ReturnType<typeof suggestedReplyMessage>;
	answerId: () => string;
	check: (answer: Answer) => Promise<Arrival>;
	post: (one: Sending) => Promise<"done" | { readonly refused: string | undefined }>;
	words: (key: string) => string;
	changed: () => void;
}) {
	const draft = options.draft ?? {};
	let going: Promise<void> | undefined;
	const root = element("div", "talk__suggestions");
	const group = element("div", "agent-chat__options talk-question__options");
	group.setAttribute("role", "group");
	group.setAttribute("aria-label", t("team.message.suggestedReplies"));
	group.addEventListener("pointerdown", (event) => event.preventDefault());
	const note = element("p", "talk-question__note");
	note.setAttribute("role", "status");
	root.append(group, note);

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
				draft.refusal = { seq, why: UNREACHABLE, unconfirmed: previous };
				return;
			}
			const offer = current();
			if (result === "arrived" || offer?.seq !== seq || !offer.choices.includes(text)) return;
		}
		const one = named(again?.clientId ?? options.answerId(), said);
		const outcome = await options.post(one);
		// The computer's capabilities may still be loading when a send ends.
		// Keep its name even if the buttons are temporarily absent.
		if (outcome !== "done" && !draft.denied && seq > (draft.through ?? 0)) {
			draft.refusal = {
				seq, why: refusedKey(outcome.refused, seq),
				unconfirmed: UNSURE.has(outcome.refused) ? one.answer : again,
			};
		}
	}

	function buttonFor(seq: number, text: string) {
		const button = withMessageLang(element("button", "agent-chat__option talk-question__option", text), text);
		button.type = "button";
		button.addEventListener("click", () => {
			const offer = current();
			if (going || !button.isConnected || offer?.seq !== seq || !offer.choices.includes(text)) return;
			// Disabled buttons lose focus. Stay on this message unless a field
			// has the keyboard, and return to the same button on refusal.
			const row = root.parentElement!;
			if (group.contains(document.activeElement) || document.activeElement === document.body) {
				row.tabIndex = -1;
				row.focus({ preventScroll: true });
			}
			going = send(seq, text).finally(() => {
				going = undefined;
				options.changed();
				if (button.isConnected && document.activeElement === row) button.focus({ preventScroll: true });
			});
			options.changed();
		});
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
			const row = offer && list.querySelector<HTMLElement>(`:scope > [data-seq="${offer.seq}"]`);
			if (!offer || !row) {
				root.remove();
				return;
			}
			const key = JSON.stringify(offer);
			if (key !== drawn) {
				drawn = key;
				group.replaceChildren(...offer.choices.map((text) => buttonFor(offer.seq, text)));
			}
			for (const button of group.querySelectorAll("button")) button.disabled = !!going;
			const why = !going && draft.refusal?.seq === offer.seq ? draft.refusal.why : undefined;
			const line = why ? options.words(why) : "";
			if (note.textContent !== line) note.textContent = line;
			if (root.parentElement !== row) row.insertBefore(root, row.querySelector(":scope > .chat__meta"));
		},
	};
}
