import { afterEach, describe, expect, it, vi } from "vitest";
import {
	lookupSecondaryWindow,
	pollForWindow,
	type RevealableSecondaryWindow,
	revealSecondaryWindow,
	SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
	SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
	SECONDARY_WINDOW_REVEAL_TIMEOUT_MS,
	secondaryWindowOpening,
} from "./secondaryWindowOperation";

afterEach(() => {
	vi.useRealTimers();
});

function revealableWindow(): RevealableSecondaryWindow {
	return {
		show: vi.fn(async () => {}),
		unminimize: vi.fn(async () => {}),
		setFocus: vi.fn(async () => {}),
	};
}

describe("secondary window operations", () => {
	it("bounds a reveal callback that never settles", async () => {
		vi.useFakeTimers();
		const window = revealableWindow();
		vi.mocked(window.show).mockImplementation(() => new Promise<void>(() => {}));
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

	it("polls until the window appears, or returns null when stopped or timed out", async () => {
		vi.useFakeTimers();
		const target = revealableWindow();
		const find = vi
			.fn<() => Promise<RevealableSecondaryWindow | null>>()
			.mockResolvedValueOnce(null)
			.mockResolvedValueOnce(null)
			.mockResolvedValueOnce(target);

		const found = pollForWindow(find, 1_000, 100);
		await vi.advanceTimersByTimeAsync(250);
		await expect(found).resolves.toBe(target);
		expect(find).toHaveBeenCalledTimes(3);

		let stopped = false;
		const findNever = vi.fn(async () => null);
		const cancelled = pollForWindow(findNever, 1_000, 100, () => stopped);
		await vi.advanceTimersByTimeAsync(150);
		stopped = true;
		await vi.advanceTimersByTimeAsync(100);
		await expect(cancelled).resolves.toBeNull();

		const findTimedOut = vi.fn(async () => null);
		const timedOut = pollForWindow(findTimedOut, 250, 100);
		await vi.advanceTimersByTimeAsync(300);
		await expect(timedOut).resolves.toBeNull();
	});

	it("bounds a stalled poll lookup by the remaining polling deadline", async () => {
		vi.useFakeTimers();
		const find = vi
			.fn<() => Promise<RevealableSecondaryWindow | null>>()
			.mockResolvedValueOnce(null)
			.mockImplementationOnce(() => new Promise(() => {}));

		const pending = expect(pollForWindow(find, 500, 100)).rejects.toThrow(
			"secondary window lookup timed out",
		);
		await vi.advanceTimersByTimeAsync(550);
		await pending;
	});
});

describe("a secondary window that opens on a busy machine", () => {
	it("is shown within the time it is given", async () => {
		vi.useFakeTimers();
		const window = revealableWindow();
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
	it.each<[string, (opening: Opening, window: RevealableSecondaryWindow) => Promise<unknown>]>([
		["lookup", (opening) => opening.lookup(() => new Promise(() => {}))],
		["creation", (opening) => opening.create(() => new Promise(() => {}))],
		["reveal", (opening, window) => opening.reveal(window)],
	])(
		"gives a secondary window %s what an earlier step left of its opening's time",
		async (step, unanswered) => {
			vi.useFakeTimers();
			const window = revealableWindow();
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
