// How the team client store paces what it asks of a host.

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
