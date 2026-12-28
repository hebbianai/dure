/** What a conversation's agent asks the person, or Dure offers them, between
 * the messages and the box (#3113, #4429). */
import { element } from "./dom";
import { keepReadingCards } from "./requestCardsScroll";

export interface TalkAskArea {
	readonly root: HTMLElement;
	/** Whether the card asks about the changes of the agent's last turn. */
	readonly asksAboutChanges: () => boolean;
	/** Draws the card again only where it changed, so a button under the finger,
	 * or under a screen reader's focus, stays the one there. */
	paint(): void;
}

export function createTalkAskArea(options: {
	readonly card: () => HTMLElement | undefined;
	/** The card asks about the last turn's changes from now on, or no longer. */
	readonly aboutChanged: () => void;
	/** The card took its room from the messages, or gave it back. */
	readonly resized: () => void;
}): TalkAskArea {
	const root = element("ul", "talk__asks");
	root.hidden = true;
	let aboutChanges = false;
	return {
		root,
		asksAboutChanges: () => aboutChanges,
		paint() {
			const card = options.card();
			const about = card?.dataset.cloudChanges !== undefined;
			if (about !== aboutChanges) {
				aboutChanges = about;
				options.aboutChanged();
			}
			if (card?.outerHTML === root.firstElementChild?.outerHTML) return;
			keepReadingCards(root, () => {
				root.replaceChildren(...(card ? [card] : []));
				root.hidden = !card;
			});
			options.resized();
		},
	};
}
