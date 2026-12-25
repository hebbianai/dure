/** The backend ends one turn and starts the next queued one in two steps.
 * Allow for the brief gap before saying the queue waits for the session. */
export const QUEUED_WITHOUT_TURN_MS = 5_000;

/** A queued message waits for the session to run again if the session ended,
 * a runtime change failed to start it, or the backend cannot yet attach to
 * the provider (#3099). A known exit or runtime repair takes effect immediately.
 * Otherwise the queue must stay nonempty without an active turn for
 * QUEUED_WITHOUT_TURN_MS. */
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
