/** How often a visible Browser pane reads its page (#1207). Each read costs
 * the browser a capture, and a still page's frames come back byte for byte
 * the same. Once the frame shown has come back `STILL_REPEATS` more times in
 * a row, the pane reads about once a second. It reads at full rate again from
 * the first frame that differs, while the person's input is under way, and
 * for `AFTER_INPUT_MS` after it, so a click's page load never waits. */
export const STILL_REPEATS = 3;
export const STILL_READ_MS = 1000;
export const AFTER_INPUT_MS = 2000;

export class FramePace {
	private last?: string;
	private repeats = 0;
	private fullRateUntil = Number.NEGATIVE_INFINITY;
	private paused?: () => void;

	constructor(private readonly now: () => number = () => performance.now()) {}

	/** Counts the frame the pane shows, by its encoded image. */
	shown(image: string) {
		if (image === this.last) this.repeats++;
		else {
			this.last = image;
			this.repeats = 0;
		}
	}

	/** The person did something in the pane, or it shows another page: full
	 * rate now and for `AFTER_INPUT_MS`. */
	wake() {
		this.repeats = 0;
		this.fullRateUntil = this.now() + AFTER_INPUT_MS;
		this.resume();
	}

	/** Ends the current pause, if any, without changing the pace. */
	resume() {
		const paused = this.paused;
		this.paused = undefined;
		paused?.();
	}

	get still() {
		return this.repeats >= STILL_REPEATS && this.now() >= this.fullRateUntil;
	}

	/** Resolves when the next read may go: at once at full rate, else after
	 * `STILL_READ_MS`, or sooner on `wake` or `resume`. A newer pause ends an
	 * older one. */
	next(): Promise<void> {
		if (!this.still) return Promise.resolve();
		this.resume();
		return new Promise((resolve) => {
			const done = () => {
				clearTimeout(timer);
				if (this.paused === done) this.paused = undefined;
				resolve();
			};
			const timer = setTimeout(done, STILL_READ_MS);
			this.paused = done;
		});
	}
}
