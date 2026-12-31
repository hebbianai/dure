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

type RequestControl = HTMLButtonElement | HTMLInputElement;

export interface RequestPresses {
	/** The cards as they are drawn now. When they change, any may have moved. */
	place(keys: readonly string[]): void;
	/** Hold a newly revealed answer without holding the other answers again. */
	hold(key: string): void;
	/** Whether a replacement answer is still held. */
	holding(key: string): boolean;
	/** Holds a control while the card is new or `off` says so. A button
	 * answers on a press, a checkbox only changes its own state. */
	wire(button: HTMLButtonElement, key: string, off: () => boolean, answer: () => void): () => void;
	wire(check: HTMLInputElement, key: string, off: () => boolean): () => void;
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
	const drawn = new Set<WeakRef<RequestControl>>();
	const refreshes = new WeakMap<RequestControl, () => void>();
	/** The last press, on the card it began on, or null for one that was held. */
	let press: { readonly on: string | null; readonly at: number } | undefined;
	// An answer can replace a non-answer without changing the set of cards.
	const answers = new Map<string, number>();
	/** Settle all the buttons on one clock reading, also when the timer fires early. */
	const settle = () => {
		clearTimeout(timer);
		const time = now();
		held = time < placedAt + NEW_CARD_HOLD_MS;
		let next = held ? placedAt + NEW_CARD_HOLD_MS : Infinity;
		for (const [key, until] of answers) {
			if (until <= time) answers.delete(key);
			else next = Math.min(next, until);
		}
		for (const ref of drawn) {
			const button = ref.deref();
			if (button) refreshes.get(button)?.();
		}
		if (next < Infinity) timer = setTimeout(settle, Math.ceil(next - time));
	};
	return {
		place(keys) {
			for (const ref of drawn) if (!ref.deref()) drawn.delete(ref);
			const cards = JSON.stringify(keys);
			if (cards === placed) return;
			placed = cards;
			placedAt = now();
			settle();
		},
		holding: (key) => answers.has(key),
		hold(key) {
			press = undefined;
			answers.set(key, now() + NEW_CARD_HOLD_MS);
			settle();
		},
		wire(button: RequestControl, key: string, off: () => boolean, answer?: () => void) {
			const waiting = () => held || answers.has(key);
			const refresh = () => {
				button.disabled = off() || waiting();
			};
			const begin = () => {
				press = { on: waiting() ? null : key, at: now() };
			};
			drawn.add(new WeakRef(button));
			refreshes.set(button, refresh);
			refresh();
			if (held && timer === undefined) settle();
			if (!answer || button instanceof HTMLInputElement) return refresh;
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
				if (began && !waiting() && !off()) answer();
			});
			return refresh;
		},
	};
}
