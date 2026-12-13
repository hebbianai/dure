/** What `promise` settles to, or `fallback` when it has not settled within
 * `ms`: for a wait that must end although the work it waits on may never
 * answer (a native call left pending). A rejection that comes first still
 * rejects; the timer is cleared either way. */
export async function settleWithin<T, F>(
	promise: Promise<T>,
	ms: number,
	fallback: F,
): Promise<T | F> {
	let timer: ReturnType<typeof setTimeout> | undefined;
	try {
		return await Promise.race([
			promise,
			new Promise<F>((resolve) => {
				timer = setTimeout(() => resolve(fallback), ms);
			}),
		]);
	} finally {
		clearTimeout(timer);
	}
}
