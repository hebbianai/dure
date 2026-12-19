/** Another window's turn at the list stored under `storageKey`. While it lasts,
 * a change this window asks for has to wait. */
export async function anotherWindowsTurn(storageKey: string) {
	let end!: () => void;
	const over = new Promise<void>((resolve) => {
		end = resolve;
	});
	await new Promise<void>((began) => {
		void navigator.locks.request(
			`dure:durable-store:${storageKey}`,
			{ mode: "exclusive" },
			() => {
				began();
				return over;
			},
		);
	});
	return { end };
}
