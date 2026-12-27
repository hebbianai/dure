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
	/** Whether the cards take no press now. The buttons' look and the presses
	 * read this one answer, so a button that looks ready takes its press. */
	let held = true;
	let timer: ReturnType<typeof setTimeout> | undefined;
	/** The buttons drawn so far. The drawings they were in come and go. */
	const drawn = new Set<WeakRef<HTMLButtonElement>>();
	const refreshes = new WeakMap<HTMLButtonElement, () => void>();
	/** The last press, on the card it began on, or null for one that was held. */
	let press: { readonly on: string | null; readonly at: number } | undefined;
	/** Holds or frees every button in one go: buttons that came on one after
	 * another lost the press on the last of a card that looked ready. */
	const hold = (next: boolean) => {
		held = next;
		for (const ref of drawn) {
			const button = ref.deref();
			if (button) refreshes.get(button)?.();
		}
	};
	/** Frees the cards once they stood long enough, or looks again then. */
	const settle = () => {
		clearTimeout(timer);
		const left = placedAt + NEW_CARD_HOLD_MS - now();
		// Again when the timer fires a moment early, as the clock is coarse.
		if (left > 0) timer = setTimeout(settle, Math.ceil(left));
		else hold(false);
	};
	return {
		place(keys) {
			for (const ref of drawn) if (!ref.deref()) drawn.delete(ref);
			const cards = JSON.stringify(keys);
			if (cards === placed) return;
			placed = cards;
			placedAt = now();
			hold(true);
			settle();
		},
		wire(button, key, off, answer) {
			const refresh = () => {
				button.disabled = off() || held;
			};
			const begin = () => {
				press = { on: held ? null : key, at: now() };
			};
			drawn.add(new WeakRef(button));
			refreshes.set(button, refresh);
			refresh();
			if (held) settle();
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
				if (began && !held && !off()) answer();
			});
			return refresh;
		},
	};
}
