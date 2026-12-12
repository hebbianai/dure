// How the team client store paces what it asks of a host.

/** No wait a host names is longer than an hour. */
const MAX_BUSY_MS = 3_600_000;
/** The longest wait of the store's own between two tries. */
export const MAX_RETRY_MS = 30_000;

/** Runs `reads` with at most `limit` under way at once, in order. */
export async function inTurn<T>(reads: readonly (() => Promise<T>)[], limit: number): Promise<T[]> {
	const done: T[] = [];
	let next = 0;
	const reader = async () => {
		while (next < reads.length) {
			const at = next++;
			done[at] = await reads[at]();
		}
	};
	await Promise.all(Array.from({ length: Math.min(limit, reads.length) }, reader));
	return done;
}

/** `ms`, and up to half again: two windows that wait alike do not meet
 * again, and neither tries sooner. */
export const spread = (ms: number) => ms * (1 + Math.random() / 2);

/** The waits between tries of a read that found the host away or busy. */
export interface Retries {
	/** Waits before the next try: longer each time up to the longest, and
	 * never shorter than the host asked for. */
	wait(askedMs?: number): Promise<void>;
	/** The host was just found: a wait of the store's own ends, and the next
	 * starts short again. One the host asked for goes on. */
	wake(): void;
}

export function retries(firstMs: number): Retries {
	let own = firstMs;
	let end = () => {};
	return {
		async wait(askedMs = 0) {
			// Spread below the hour, so it is never the same for two windows.
			const pause = spread(Math.min(Math.max(own, askedMs), MAX_BUSY_MS / 1.5));
			own = Math.min(own * 2, MAX_RETRY_MS);
			await new Promise<void>((resume) => {
				const timer = setTimeout(resume, pause);
				if (askedMs === 0)
					end = () => {
						clearTimeout(timer);
						resume();
					};
			});
			end = () => {};
		},
		wake() {
			own = firstMs;
			end();
		},
	};
}
