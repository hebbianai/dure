type MicrotaskScheduler = (operation: () => void) => void;

/** Coalesces storage events without dropping one that arrives during hydrate. */
export class DurableRehydrationCoordinator {
	private pending = false;
	private running = false;
	private disposed = false;
	/** Callers the next hydrate answers, and those the running one does. */
	private waiting: Array<() => void> = [];
	private answering: Array<() => void> = [];

	constructor(
		private readonly rehydrate: () => Promise<void>,
		private readonly onError: (error: unknown) => void = () => undefined,
		private readonly schedule: MicrotaskScheduler = globalThis.queueMicrotask.bind(
			globalThis,
		),
	) {}

	/** Resolves once a hydrate that began after this call is over, however it
	 * went, or the coordinator is disposed. */
	request(): Promise<void> {
		if (this.disposed) return Promise.resolve();
		this.pending = true;
		const over = new Promise<void>((resolve) => this.waiting.push(resolve));
		this.start();
		return over;
	}

	dispose(): void {
		this.disposed = true;
		this.pending = false;
		this.answer(this.answering);
		this.answer(this.waiting);
	}

	private start(): void {
		if (this.running) return;
		this.running = true;
		this.schedule(() => void this.drain());
	}

	private answer(callers: Array<() => void>): void {
		for (const resolve of callers.splice(0)) resolve();
	}

	private async drain(): Promise<void> {
		try {
			while (this.pending && !this.disposed) {
				this.pending = false;
				this.answering = this.waiting.splice(0);
				try {
					await this.rehydrate();
				} catch (error) {
					this.onError(error);
				} finally {
					this.answer(this.answering);
				}
			}
		} finally {
			this.running = false;
			if (this.pending && !this.disposed) this.start();
		}
	}
}
