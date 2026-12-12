/**
 * The answer buttons of request cards that are drawn anew as things change.
 *
 * A press answers the request it began on, and a card that just came to where
 * it stands takes none yet: it may have been meant for what stood there
 * before. Keys follow the same rules. The desktop's card has the same ones
 * (`AgentPendingRequestCard`).
 */

/** How long a card takes no answer once it is new or may have moved. */
export const NEW_CARD_HOLD_MS = 500;

export interface RequestPresses {
	/** The cards as they are drawn now. When they change, any may have moved. */
	place(keys: readonly string[]): void;
	/** Makes `button` answer for the card `key`, unless it is `busy`. */
	wire(
		button: HTMLButtonElement,
		key: string,
		busy: boolean,
		answer: () => void,
	): void;
}

export function createRequestPresses(
	now: () => number = () => Date.now(),
): RequestPresses {
	let placed = "";
	let placedAt = now();
	let beganOn: string | undefined;
	const heldFor = () => placedAt + NEW_CARD_HOLD_MS - now();
	return {
		place(keys) {
			const cards = JSON.stringify(keys);
			if (cards === placed) return;
			placed = cards;
			placedAt = now();
		},
		wire(button, key, busy, answer) {
			const held = heldFor();
			button.disabled = busy || held > 0;
			if (!busy && held > 0) {
				setTimeout(() => {
					button.disabled = false;
				}, held);
			}
			button.addEventListener("pointerdown", () => {
				beganOn = key;
			});
			button.addEventListener("keydown", (event) => {
				// A key held down answers once, not every card that follows.
				if (event.repeat && event.key === "Enter") event.preventDefault();
			});
			button.addEventListener("click", (event) => {
				// Keys and assistive technology click without a pointer.
				const began = event.detail === 0 || beganOn === key;
				beganOn = undefined;
				if (began && heldFor() <= 0) answer();
			});
		},
	};
}
