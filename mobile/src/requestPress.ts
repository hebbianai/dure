/**
 * The answer buttons of request cards that are drawn anew as things change.
 *
 * A press answers the request it began on, and a card that is new or may have
 * moved takes no press yet: it may be one meant for what stood there before.
 * Keys follow the same rules. The desktop's card has the same ones
 * (`AgentPendingRequestCard`).
 */

/** How long a card takes no press once it is new or may have moved. */
export const NEW_CARD_HOLD_MS = 500;

/** No click still belongs to a press that began longer ago. */
const PRESS_MS = 5_000;

export interface RequestPresses {
	/** The cards as they are drawn now. When they change, any may have moved. */
	place(keys: readonly string[]): void;
	/** Makes `button` answer for the card `key`. It is off while the card is
	 * held or `off` says so; call what this returns when that changes. */
	wire(
		button: HTMLButtonElement,
		key: string,
		off: () => boolean,
		answer: () => void,
	): () => void;
}

export function createRequestPresses(): RequestPresses {
	// A clock nobody sets.
	const now = () => performance.now();
	let placed = "";
	let placedAt = now();
	/** The last press, on the card it began on, or null for one that was held. */
	let press: { readonly on: string | null; readonly at: number } | undefined;
	const heldFor = () => placedAt + NEW_CARD_HOLD_MS - now();
	return {
		place(keys) {
			const cards = JSON.stringify(keys);
			if (cards === placed) return;
			placed = cards;
			placedAt = now();
		},
		wire(button, key, off, answer) {
			const refresh = () => {
				const held = heldFor();
				button.disabled = off() || held > 0;
				// Again when a timer fires a moment early, as the clock is coarse.
				if (held > 0) setTimeout(refresh, Math.ceil(held));
			};
			const begin = () => {
				press = { on: heldFor() > 0 ? null : key, at: now() };
			};
			refresh();
			button.addEventListener("pointerdown", begin);
			// It became a scroll.
			button.addEventListener("pointercancel", () => {
				press = undefined;
			});
			button.addEventListener("keydown", (event) => {
				if (event.key !== "Enter" && event.key !== " ") return;
				if (!event.repeat) begin();
				// A key held down answers once, not every card that follows.
				else if (event.key === "Enter") event.preventDefault();
			});
			button.addEventListener("click", (event) => {
				const last = press && now() - press.at < PRESS_MS ? press : undefined;
				press = undefined;
				// Assistive technology clicks without a pointer or a key.
				const began = last ? last.on === key : event.detail === 0;
				if (began && heldFor() <= 0 && !off()) answer();
			});
			return refresh;
		},
	};
}
