/**
 * What every question the hub hands this window carries, whatever it asks.
 * Matches `Dispatch` in `src-tauri/src/hub/screen.rs`.
 *
 * # Why the deadline travels with the question
 *
 * The hub stops listening at its deadline for that kind of question and
 * tells the phone the computer did not answer. A window watching slow work,
 * such as a launch or an account switch, must stop watching before then and
 * say the work is still running, or the phone hears the hub's "no answer"
 * instead. Reading the deadline from the question leaves the hub its only
 * owner.
 */
export interface HubRoundTripDispatch {
	readonly request_id: string;
	/** How long the hub listens for the answer, counted from when it asked. */
	readonly answer_within_ms: number;
}

/** Kept back from the hub's deadline: once the watch stops, the answer is
 * still built and handed back. */
const ANSWER_RESERVE_MS = 2_000;

/**
 * When a window watching slow work stops watching and answers, given when
 * it received the question.
 *
 * A question without a usable deadline is answered at once. Outwaiting the
 * hub is the one mistake here the phone cannot recover from.
 */
export function answerBy(
	dispatch: HubRoundTripDispatch,
	receivedAt: number,
): number {
	const within = Number.isFinite(dispatch.answer_within_ms)
		? dispatch.answer_within_ms
		: 0;
	return receivedAt + Math.max(0, within - ANSWER_RESERVE_MS);
}
