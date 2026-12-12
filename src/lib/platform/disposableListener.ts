/** Ends a listener that may still be registering. */
export function disposableListener(
	registration: Promise<() => void>,
): () => void {
	let disposed = false;
	let stop: (() => void) | undefined;
	void registration
		.then((unlisten) => {
			if (disposed) unlisten();
			else stop = unlisten;
		})
		.catch(() => {});
	return () => {
		disposed = true;
		stop?.();
	};
}
