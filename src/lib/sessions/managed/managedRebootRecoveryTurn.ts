/** One recovery at a time: the unattended reboot recovery pass and an
 * explicit Restore all replace the same sources, so neither starts while the
 * other runs. */
let inFlight: Promise<boolean> | undefined;

function hold(slot: Promise<boolean>): Promise<boolean> {
	inFlight = slot;
	void slot.finally(() => {
		if (inFlight === slot) inFlight = undefined;
	});
	return slot;
}

/** Run an explicitly requested recovery once no unattended pass is running,
 * and hold later passes off until it settles. */
export async function runExclusiveOfRebootRecovery<T>(
	operation: () => Promise<T>,
): Promise<T> {
	while (inFlight) {
		await inFlight.catch(() => false);
	}
	const run = operation();
	hold(
		run.then(
			() => true,
			() => false,
		),
	);
	return run;
}

/** Start one unattended pass, or join the recovery already running. Timer,
 * focus and store wakes that overlap share one promise. Resolves whether the
 * pass changed anything; a failed pass is logged and changes nothing. */
export function runRebootRecoveryPass(
	converge: () => Promise<boolean>,
): Promise<boolean> {
	return (
		inFlight ??
		hold(
			converge().catch((error: unknown) => {
				console.warn("[automatic managed reboot recovery]", { error });
				return false;
			}),
		)
	);
}
