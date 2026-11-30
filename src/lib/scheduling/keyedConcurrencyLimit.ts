/** Runs at most `limit` tasks at a time per key; the rest wait in the order
 * they arrived. A task that fails frees its place like one that succeeds. */
export type KeyedConcurrencyLimit = <T>(
	key: string,
	task: () => Promise<T>,
) => Promise<T>;

interface Lane {
	running: number;
	readonly waiting: (() => void)[];
}

export function createKeyedConcurrencyLimit(
	limit: number,
): KeyedConcurrencyLimit {
	if (!Number.isInteger(limit) || limit < 1) {
		throw new RangeError("A concurrency limit must be a positive integer");
	}
	const lanes = new Map<string, Lane>();
	return <T>(key: string, task: () => Promise<T>) =>
		new Promise<T>((resolve, reject) => {
			let lane = lanes.get(key);
			if (!lane) {
				lane = { running: 0, waiting: [] };
				lanes.set(key, lane);
			}
			const current = lane;
			const begin = () => {
				current.running += 1;
				let running: Promise<T>;
				try {
					running = task();
				} catch (error) {
					running = Promise.reject(error);
				}
				void running.then(resolve, reject).finally(() => {
					current.running -= 1;
					const next = current.waiting.shift();
					if (next) next();
					else if (current.running === 0) lanes.delete(key);
				});
			};
			if (current.running < limit) begin();
			else current.waiting.push(begin);
		});
}
