/** One pass at a time. */
let inFlight: Promise<boolean> | undefined;

/** Start one unattended pass, or join the one already running. Timer, focus
 * and store wakes that overlap share one promise. Resolves whether the pass
 * changed anything; a failed pass is logged and changes nothing. */
export function runRebootRecoveryPass(
	converge: () => Promise<boolean>,
): Promise<boolean> {
	inFlight ??= converge()
		.catch((error: unknown) => {
			console.warn("[automatic managed reboot recovery]", { error });
			return false;
		})
		.finally(() => {
			inFlight = undefined;
		});
	return inFlight;
}
