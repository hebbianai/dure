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

	it("re-checks immediately on window focus while empty", async () => {
		const { source, read, says } = makeSource({ status: "empty" });
		const stop = source.start();
		await settled();
		expect(read).toHaveBeenCalledTimes(1);

		says({ status: "open", workspace: WORKSPACE });
		window.dispatchEvent(new Event("focus"));
		await settled();
		expect(read).toHaveBeenCalledTimes(2);
		expect(source.getSnapshot()).toEqual(WORKSPACE);
		stop();
	});

	it("supersedes an in-flight read when onBackendUp fires", async () => {
		const resolvers: ((status: PersonalSpaceStatus | undefined) => void)[] = [];
		let backendUp: () => void = () => {};
		const read = vi.fn(() => new Promise<PersonalSpaceStatus | undefined>((resolve) => resolvers.push(resolve)));
		const source = createPersonalSpaceSource(read, (listener) => {
			backendUp = listener;
			return () => {};
		});
		const stop = source.start();
		expect(read).toHaveBeenCalledTimes(1);

		// Backend upgrades while the initial read is still in flight.
		backendUp();
		expect(read).toHaveBeenCalledTimes(2);
		// Stale first read returns `none` after upgrade: must not settle or drop the newer read.
		resolvers[0]({ status: "none" });
		await settled();
		resolvers[1]({ status: "open", workspace: WORKSPACE });
		await settled();
		expect(source.getSnapshot()).toEqual(WORKSPACE);
		stop();
	});

	it("cancels pending timers and ignores late reads on stop, and resets backoff on restart", async () => {
		const resolvers: ((status: PersonalSpaceStatus | undefined) => void)[] = [];
		const read = vi.fn(() => new Promise<PersonalSpaceStatus | undefined>((resolve) => resolvers.push(resolve)));
		const source = createPersonalSpaceSource(read, () => () => {});
		const stop1 = source.start();
		expect(read).toHaveBeenCalledTimes(1);
		// Fail twice to push backoff past 3s (3s -> 6s -> 12s).
		resolvers[0](undefined);
		await settled();
		await vi.advanceTimersByTimeAsync(3_000);
		expect(read).toHaveBeenCalledTimes(2);
		resolvers[1](undefined);
		await settled();
		await vi.advanceTimersByTimeAsync(6_000);
		expect(read).toHaveBeenCalledTimes(3);

		// Stop while read #3 is in flight: late resolution is ignored and no timer fires.
		stop1();
		resolvers[2]({ status: "open", workspace: WORKSPACE });
		await settled();
		expect(source.getSnapshot()).toBeUndefined();
		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(3);

		// Restart resets backoff back to 3s.
		const stop2 = source.start();
		expect(read).toHaveBeenCalledTimes(4);
		resolvers[3](undefined);
		await settled();
		await vi.advanceTimersByTimeAsync(3_000);
		expect(read).toHaveBeenCalledTimes(5);
		stop2();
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
