/**
 * The prompts Dure sends into one host turn, its own and each steer, and
 * which of them Claude has not taken up yet.
 *
 * Claude reports each prompt it reads as `queued`, then as `started` once it
 * folds the prompt into a running turn or begins a turn for it, or as
 * `cancelled`. Until then the prompt waits, and the host turn ends at a
 * result only once none waits (#806, #1076).
 *
 * Claude can hold a prompt behind other work for minutes: a turn of its own,
 * such as a background task's report, or a long blocking tool call. A prompt
 * Claude has queued and still not taken up after `waitingAfterMs` is published
 * as `waiting`, and as `started` or `canceled` once that ends, so whoever sent
 * it can tell it from a lost one (#1135). A prompt Claude takes up at once
 * publishes nothing.
 */

/** How long Claude may hold a prompt it queued before it reads as waiting. */
export const PROMPT_WAITING_AFTER_MS = 1_000;

/** The driver event that publishes a prompt's state; the timeline keeps it
 * as `prompt_state` evidence on the prompt's client message id. */
const PROMPT_STATE_EVENT = "provider_prompt_state";

/**
 * @param {object} options
 * @param {(kind: string, payload: object) => void} options.emit
 * @param {() => boolean} options.isCurrent Whether the turn still runs; a
 *   turn that ended publishes nothing more.
 * @param {number} options.waitingAfterMs
 */
export function createTurnPrompts({ emit, isCurrent, waitingAfterMs }) {
	/** Every prompt sent into the turn: provider message id → client message id. */
	const sent = new Map();
	/** The prompts Claude has not taken up: provider message id → hold. */
	const waiting = new Map();
	/** The client message ids Claude took up since `answered` was last asked. */
	let takenUp = [];
	const publish = (providerMessageId, state) =>
		emit(PROMPT_STATE_EVENT, { clientMessageId: sent.get(providerMessageId), state });
	return Object.freeze({
		/** Records a prompt sent into the turn; it waits until Claude takes it up. */
		add(providerMessageId, clientMessageId) {
			sent.set(providerMessageId, clientMessageId);
			waiting.set(providerMessageId, { published: false, timer: undefined });
		},
		/** Whether the turn sent this prompt. */
		has: (providerMessageId) => sent.has(providerMessageId),
		/** The client message ids of these prompts that the turn sent. */
		clientMessageIds: (providerMessageIds) =>
			Object.freeze(
				providerMessageIds.filter((id) => sent.has(id)).map((id) => sent.get(id)),
			),
		/** Whether Claude has not taken up some prompt of the turn yet. */
		someWaiting: () => waiting.size > 0,
		/**
		 * Whether a result that names this prompt, or none, can answer the
		 * turn: it names one of the turn's prompts, or Claude has taken up
		 * all of them. A result that names none of them while one still waits
		 * ends a turn Claude ran on its own, such as a background task's
		 * report or a wakeup it scheduled, before it took that prompt up.
		 */
		answeredBy: (providerMessageId) => sent.has(providerMessageId) || waiting.size === 0,
		/** Claude queued the prompt; from now on, holding it counts. */
		queued(providerMessageId) {
			const hold = waiting.get(providerMessageId);
			if (!hold || hold.timer !== undefined) return;
			hold.timer = setTimeout(() => {
				if (!isCurrent() || waiting.get(providerMessageId) !== hold) return;
				hold.published = true;
				publish(providerMessageId, "waiting");
			}, waitingAfterMs);
			hold.timer.unref?.();
		},
		/** Claude took the prompt up (`started`) or dropped it (`canceled`). */
		settle(providerMessageId, state) {
			const hold = waiting.get(providerMessageId);
			if (!hold) return;
			waiting.delete(providerMessageId);
			clearTimeout(hold.timer);
			if (state === "started") takenUp.push(sent.get(providerMessageId));
			if (hold.published && isCurrent()) publish(providerMessageId, state);
		},
		/** The client message ids a result answers: what Claude took up since the
		 * result before it. */
		answered() {
			const ids = takenUp;
			takenUp = [];
			return ids;
		},
		/** The turn ended; no prompt of it is published any more. */
		close() {
			for (const { timer } of waiting.values()) clearTimeout(timer);
		},
	});
}
