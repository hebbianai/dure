// A group of services a window starts together and stops together. Each
// install hands back its cleanup to the group, which owns it from then on.

/**
 * Starts the services `install` hands to `own`, and returns the stop for all
 * of them. A failing install stops those started before it and throws. The
 * stop runs every cleanup once, newest first: a failing cleanup is reported
 * under `name` and does not keep the rest from running, and the stop then
 * throws the first failure.
 */
export function startWindowServices(
	name: string,
	install: (own: (cleanup: () => void) => void) => void,
): () => void {
	const cleanups: Array<() => void> = [];
	const retire = (): unknown[] => {
		const failures: unknown[] = [];
		// Drain the owned handles before invoking potentially reentrant cleanup.
		for (const cleanup of cleanups.splice(0).reverse()) {
			try {
				cleanup();
			} catch (error) {
				failures.push(error);
			}
		}
		for (const error of failures) {
			console.error(`[${name}] cleanup failed`, error);
		}
		return failures;
	};
	try {
		install((cleanup) => {
			cleanups.push(cleanup);
		});
	} catch (error) {
		retire();
		throw error;
	}
	return () => {
		const failures = retire();
		if (failures.length > 0) throw failures[0];
	};
}
