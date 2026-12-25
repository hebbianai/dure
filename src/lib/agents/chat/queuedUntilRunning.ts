/** The backend ends one turn and starts the next queued one in two steps.
 * Allow for the brief gap before saying the queue waits for the session. */
export const QUEUED_WITHOUT_TURN_MS = 5_000;

/** A known stop takes effect immediately. Otherwise the queue must have
 * stayed nonempty without an active turn for QUEUED_WITHOUT_TURN_MS. */
export function queuedUntilRunning({
	runtimeRepair,
	providerExit,
	queuedWithoutTurn,
}: {
	runtimeRepair: boolean;
	providerExit: boolean;
	queuedWithoutTurn: boolean;
}): boolean {
	return runtimeRepair || providerExit || queuedWithoutTurn;
}
