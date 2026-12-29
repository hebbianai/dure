// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PersonalSpaceStatus } from "@/lib/ipc/personalWorkspace";
import { createPersonalSpaceSource, PERSONAL_EMPTY_POLL_MS } from "@/lib/team/personalSpace";

const WORKSPACE = { organization: "org-mine", person: "prn-me" };

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function makeSource(initial: PersonalSpaceStatus | undefined) {
	let answer = initial;
	let backendUp: () => void = () => {};
	const read = vi.fn(async () => answer);
	const stopUp = vi.fn();
	const source = createPersonalSpaceSource(read, (listener) => {
		backendUp = listener;
		return stopUp;
	});
	return {
		source,
		read,
		stopUp,
		says(next: PersonalSpaceStatus | undefined) {
			answer = next;
		},
		up() {
			backendUp();
		},
	};
}

const settled = () => vi.advanceTimersByTimeAsync(0);

describe("the personal workspace source", () => {
	it("opens immediately and stops polling once the workspace is open", async () => {
		const { source, read } = makeSource({ status: "open", workspace: WORKSPACE });
		const told = vi.fn();
		source.subscribe(told);
		const stop = source.start();
		await settled();
		expect(source.getSnapshot()).toEqual(WORKSPACE);
		expect(told).toHaveBeenCalledTimes(1);
		window.dispatchEvent(new Event("focus"));
		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(1);
		stop();
	});

	it("polls quietly while empty and stops once a message or Work open founds the workspace", async () => {
		const { source, read, says } = makeSource({ status: "empty" });
		const stop = source.start();
		await settled();
		expect(source.getSnapshot()).toBeUndefined();
		expect(read).toHaveBeenCalledTimes(1);

		await vi.advanceTimersByTimeAsync(PERSONAL_EMPTY_POLL_MS - 1);
		expect(read).toHaveBeenCalledTimes(1);
		says({ status: "open", workspace: WORKSPACE });
		await vi.advanceTimersByTimeAsync(1);
		expect(read).toHaveBeenCalledTimes(2);
		expect(source.getSnapshot()).toEqual(WORKSPACE);

		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(2);
		stop();
	});

	it("records an open workspace immediately via opened() and stops pending empty polls", async () => {
		const { source, read } = makeSource({ status: "empty" });
		const told = vi.fn();
		source.subscribe(told);
		const stop = source.start();
		await settled();
		expect(read).toHaveBeenCalledTimes(1);

		source.opened(WORKSPACE);
		expect(source.getSnapshot()).toEqual(WORKSPACE);
		expect(told).toHaveBeenCalledTimes(1);
		// Idempotent for the same workspace.
		source.opened({ ...WORKSPACE });
		expect(told).toHaveBeenCalledTimes(1);

		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(1);
		stop();
	});

	it.each<PersonalSpaceStatus>([{ status: "none" }, { status: "unavailable" }])(
		"stops without a retry loop on $status, and re-checks only when the local backend comes up",
		async (status) => {
			const { source, read, says, up } = makeSource(status);
			const stop = source.start();
			await settled();
			expect(source.getSnapshot()).toBeUndefined();
			expect(read).toHaveBeenCalledTimes(1);

			window.dispatchEvent(new Event("focus"));
			await vi.advanceTimersByTimeAsync(120_000);
			expect(read).toHaveBeenCalledTimes(1);

			says({ status: "open", workspace: WORKSPACE });
			up();
			await settled();
			expect(read).toHaveBeenCalledTimes(2);
			expect(source.getSnapshot()).toEqual(WORKSPACE);
			stop();
		},
	);

	it("retries with backoff while unreachable and cleans up timers and listeners on stop", async () => {
		const { source, read, stopUp, says } = makeSource(undefined);
		const stop = source.start();
		await settled();
		expect(read).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(read).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(5_999);
		expect(read).toHaveBeenCalledTimes(2);
		says({ status: "open", workspace: WORKSPACE });
		await vi.advanceTimersByTimeAsync(1);
		expect(read).toHaveBeenCalledTimes(3);
		expect(source.getSnapshot()).toEqual(WORKSPACE);
		stop();
		expect(stopUp).toHaveBeenCalledTimes(1);
	});
});
