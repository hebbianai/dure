import { afterEach, describe, expect, it, vi } from "vitest";
import {
	type CreatedSecondaryWindow,
	revealSecondaryWindow,
	lookupSecondaryWindow,
	secondaryWindowOpening,
	SECONDARY_WINDOW_EVENT_TIMEOUT_MS,
	SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
	SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
	SECONDARY_WINDOW_REVEAL_TIMEOUT_MS,
	waitForSecondaryWindowCreation,
} from "./secondaryWindowOperation";

afterEach(() => {
	vi.useRealTimers();
});

describe("secondary window operations", () => {
	it("recovers a missed created event through the stable label", async () => {
		vi.useFakeTimers();
		const unlisten = vi.fn();
		const window = {
			show: vi.fn(async () => {}),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
			once: vi.fn(async () => unlisten),
		};
		const pending = waitForSecondaryWindowCreation(window, async () => window);
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_EVENT_TIMEOUT_MS);

		await expect(pending).resolves.toBe(window);
		expect(unlisten).toHaveBeenCalledTimes(2);
	});

	it("bounds a reveal callback that never settles", async () => {
		vi.useFakeTimers();
		const window = {
			show: vi.fn(() => new Promise<void>(() => {})),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
		};
		const pending = expect(revealSecondaryWindow(window)).rejects.toThrow(
			"secondary window reveal timed out",
		);
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_REVEAL_TIMEOUT_MS);

		await pending;
		expect(window.unminimize).not.toHaveBeenCalled();
		expect(window.setFocus).not.toHaveBeenCalled();
	});

	it("bounds the initial stable-label lookup", async () => {
		vi.useFakeTimers();
		const pending = expect(
			lookupSecondaryWindow(() => new Promise(() => {})),
		).rejects.toThrow("secondary window lookup timed out");

		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS);
		await pending;
	});

	it("uses the remaining lookup deadline when a later poll stalls", async () => {
		vi.useFakeTimers();
		const find = vi
			.fn<() => Promise<CreatedSecondaryWindow | null>>()
			.mockResolvedValueOnce(null)
			.mockImplementationOnce(() => new Promise(() => {}));
		const window = {
			show: vi.fn(async () => {}),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
			once: vi.fn(async () => () => {}),
		};
		const pending = expect(
			waitForSecondaryWindowCreation(window, find),
		).rejects.toThrow("secondary window lookup timed out");

		await vi.advanceTimersByTimeAsync(
			SECONDARY_WINDOW_EVENT_TIMEOUT_MS +
				SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
		);
		await pending;
	});
});

describe("a secondary window that opens on a busy machine", () => {
	/** A window whose events the test sends when it chooses. */
	function slowWindow() {
		const send: { created?: () => void; error?: (payload: unknown) => void } =
			{};
		const window: CreatedSecondaryWindow = {
			show: vi.fn(async () => {}),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
			once: vi.fn(
				async (
					event: string,
					handler: (event: { payload: never }) => void,
				) => {
					if (event === "tauri://created")
						send.created = () => handler({ payload: undefined as never });
					if (event === "tauri://error")
						send.error = (payload) => handler({ payload: payload as never });
					return () => {};
				},
			),
		};
		return { window, send };
	}

	it("is found when it is created seconds after its event was missed", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		let there = false;
		setTimeout(() => {
			there = true;
		}, 4_000);
		let found: CreatedSecondaryWindow | undefined;
		void waitForSecondaryWindowCreation(
			window,
			async () => (there ? window : null),
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).then((value) => {
			found = value;
		});

		// Where the two short limits ended the wait.
		await vi.advanceTimersByTimeAsync(
			SECONDARY_WINDOW_EVENT_TIMEOUT_MS +
				SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
		);
		expect(found).toBeUndefined();
		await vi.advanceTimersByTimeAsync(2_100);
		expect(found).toBe(window);
	});

	it("is taken from its event when that arrives late", async () => {
		vi.useFakeTimers();
		const { window, send } = slowWindow();
		let found: CreatedSecondaryWindow | undefined;
		void waitForSecondaryWindowCreation(
			window,
			() => new Promise(() => {}),
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).then((value) => {
			found = value;
		});
		await vi.advanceTimersByTimeAsync(3_000);
		send.created?.();
		await vi.advanceTimersByTimeAsync(0);

		expect(found).toBe(window);
	});

	it.each([
		["at once", 0],
		["seconds later", 3_000],
	])(
		"is the window that is there when a failure says %s that it could not be created",
		async (_when, afterMs) => {
			vi.useFakeTimers();
			const { window, send } = slowWindow();
			let there = false;
			let found: CreatedSecondaryWindow | undefined;
			void waitForSecondaryWindowCreation(
				window,
				async () => (there ? window : null),
				SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
			).then(
				(value) => {
					found = value;
				},
				() => {},
			);
			await vi.advanceTimersByTimeAsync(afterMs);
			// A second creation under one label fails once the first window is there.
			there = true;
			send.error?.("a window with this label already exists");
			await vi.advanceTimersByTimeAsync(0);

			expect(found).toBe(window);
		},
	);

	it("is still found after a look for it failed", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		let there = false;
		setTimeout(() => {
			there = true;
		}, 4_000);
		let found: CreatedSecondaryWindow | undefined;
		void waitForSecondaryWindowCreation(
			window,
			async () => {
				if (!there) throw new Error("the windows could not be listed");
				return window;
			},
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).then(
			(value) => {
				found = value;
			},
			() => {},
		);
		await vi.advanceTimersByTimeAsync(4_300);

		expect(found).toBe(window);
	});

	it("is asked for five times a second, not twenty, while it is waited for", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		const find = vi.fn(async () => null);
		void waitForSecondaryWindowCreation(
			window,
			find,
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).catch(() => {});
		// One second for the event, then two of looking.
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_EVENT_TIMEOUT_MS + 2_000);

		expect(find.mock.calls.length).toBeGreaterThanOrEqual(9);
		expect(find.mock.calls.length).toBeLessThanOrEqual(12);
	});

	it("is given up in the time it has when that is less than the wait for its event", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		let failure: unknown;
		void waitForSecondaryWindowCreation(window, async () => null, 300).catch(
			(error) => {
				failure = error;
			},
		);
		await vi.advanceTimersByTimeAsync(400);

		expect(String(failure)).toContain("secondary window creation timed out");
	});

	it("says at once when its creation fails late", async () => {
		vi.useFakeTimers();
		const { window, send } = slowWindow();
		let failure: unknown;
		void waitForSecondaryWindowCreation(
			window,
			async () => null,
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).catch((error) => {
			failure = error;
		});
		await vi.advanceTimersByTimeAsync(3_000);
		send.error?.("native creation failed");
		await vi.advanceTimersByTimeAsync(0);

		expect(failure).toBe("native creation failed");
	});

	it("is given up when it is not there by the end of the time, and not before", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		let failure: unknown;
		void waitForSecondaryWindowCreation(
			window,
			async () => null,
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		).catch((error) => {
			failure = error;
		});
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_OPEN_TIMEOUT_MS - 100);
		expect(failure).toBeUndefined();
		await vi.advanceTimersByTimeAsync(200);

		expect(String(failure)).toContain("secondary window creation timed out");
	});

	it.each(["created", "error"] as const)(
		"is looked for no more once its %s event has come late",
		async (event) => {
			vi.useFakeTimers();
			const { window, send } = slowWindow();
			const find = vi.fn(async () => null);
			void waitForSecondaryWindowCreation(
				window,
				find,
				SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
			).catch(() => {});
			await vi.advanceTimersByTimeAsync(3_000);
			send[event]?.("native creation failed");
			await vi.advanceTimersByTimeAsync(300);
			const looks = find.mock.calls.length;
			await vi.advanceTimersByTimeAsync(3_000);

			expect(looks).toBeGreaterThan(0);
			expect(find).toHaveBeenCalledTimes(looks);
		},
	);

	it("is shown within the time it is given", async () => {
		vi.useFakeTimers();
		const { window } = slowWindow();
		vi.mocked(window.show).mockImplementation(
			() => new Promise((resolve) => setTimeout(resolve, 3_000)),
		);
		const pending = revealSecondaryWindow(
			window,
			SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
		);
		await vi.advanceTimersByTimeAsync(3_000);

		await expect(pending).resolves.toBeUndefined();
		expect(window.setFocus).toHaveBeenCalledOnce();
	});

	type Opening = ReturnType<typeof secondaryWindowOpening>;
	it.each<[string, (opening: Opening, window: CreatedSecondaryWindow) => Promise<unknown>]>([
		["lookup", (opening) => opening.lookup(() => new Promise(() => {}))],
		["creation", (opening, window) => opening.creation(window, async () => null)],
		["reveal", (opening, window) => opening.reveal(window)],
	])(
		"gives a secondary window %s what an earlier step left of its opening's time",
		async (step, unanswered) => {
			vi.useFakeTimers();
			const { window } = slowWindow();
			vi.mocked(window.show).mockImplementation(() => new Promise(() => {}));
			const opening = secondaryWindowOpening();
			const looked = opening.lookup(
				() =>
					new Promise<null>((resolve) => setTimeout(() => resolve(null), 7_000)),
			);
			await vi.advanceTimersByTimeAsync(7_000);
			await expect(looked).resolves.toBeNull();

			// Three seconds are left of the ten.
			let failure: unknown;
			void unanswered(opening, window).catch((error) => {
				failure = error;
			});
			await vi.advanceTimersByTimeAsync(2_900);
			expect(failure).toBeUndefined();
			await vi.advanceTimersByTimeAsync(200);

			expect(String(failure)).toContain(`secondary window ${step} timed out`);
		},
	);
});
