interface WindowCloseRequest {
	preventDefault(): void;
}

export interface DurableWindowCloseRuntime {
	readonly prepare?: () => Promise<void> | void;
	/** Asked once the preparation is done: whether the window is to stay open,
	 *  because what the person's close asked for could not be done. The window
	 *  says so itself: nothing failed here, so no notice is shown and no close
	 *  despite failure is armed. */
	readonly stays?: () => boolean;
	readonly settleDurableState: () => Promise<void>;
	readonly close: () => Promise<void>;
	readonly onFailure?: (error: unknown) => Promise<void> | void;
}

export interface DurableWindowCloseBarrier {
	handle(event: WindowCloseRequest): Promise<void>;
	/** The app is quitting and asks its windows to close. From then on the
	 *  window closes even when it would stay: a window never holds up
	 *  quitting. */
	appQuitting(): void;
}

/** Coordinates the work that precedes one native window close. */
export function createDurableWindowCloseBarrier(
	runtime: DurableWindowCloseRuntime,
): DurableWindowCloseBarrier {
	let bypass = false;
	let closeAnywayArmed = false;
	let inFlight: Promise<void> | undefined;
	let quitting = false;
	return {
		appQuitting() {
			quitting = true;
		},
		async handle(event) {
			if (bypass) return;
			event.preventDefault();
			if (inFlight) return inFlight;
			const attempt = (async () => {
				const closeDespitePreCloseFailure = closeAnywayArmed;
				try {
					await runtime.prepare?.();
				} catch (error) {
					if (!closeDespitePreCloseFailure) {
						closeAnywayArmed = true;
						await runtime.onFailure?.(error);
						return;
					}
				}
				// Read after the preparation: a quit may begin while it runs.
				if (!quitting && runtime.stays?.()) return;
				try {
					await runtime.settleDurableState();
				} catch (error) {
					if (!closeDespitePreCloseFailure) {
						closeAnywayArmed = true;
						await runtime.onFailure?.(error);
						return;
					}
				}
				closeAnywayArmed = false;
				bypass = true;
				try {
					await runtime.close();
				} catch (error) {
					bypass = false;
					closeAnywayArmed = true;
					await runtime.onFailure?.(error);
				}
			})();
			inFlight = attempt;
			try {
				await attempt;
			} finally {
				if (inFlight === attempt) inFlight = undefined;
			}
		},
	};
}
