import { afterEach, expect, it, vi } from "vitest";
import { followDeliveryWait } from "./deliveryWait";

afterEach(() => vi.useRealTimers());

it("reads only a visible waiting page, without overlapping, and stops after release", async () => {
	vi.useFakeTimers();
	let visible = false;
	let finish: () => void = () => {};
	const read = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
	const stop = followDeliveryWait(read, () => visible);
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).not.toHaveBeenCalled();
	visible = true;
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).toHaveBeenCalledTimes(1);
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
	stop();
	finish();
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
});
