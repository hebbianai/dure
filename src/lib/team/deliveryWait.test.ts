import { afterEach, expect, it, vi } from "vitest";
import type { TeamMessage } from "@/lib/team/teamModel";
import { DELIVERY_LIMIT_MENU, followDeliveryWait, hasDeliveryWait } from "./deliveryWait";

afterEach(() => vi.useRealTimers());

it("counts Antigravity's limit-menu hold as a delivery wait", () => {
	const msg = (reason: string) =>
		({ notDelivered: [{ agent: "prn-a", reason }] }) as unknown as TeamMessage;
	expect(hasDeliveryWait([msg(DELIVERY_LIMIT_MENU)])).toBe(true);
	expect(hasDeliveryWait([msg("delivery.write_failed")])).toBe(false);
});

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
