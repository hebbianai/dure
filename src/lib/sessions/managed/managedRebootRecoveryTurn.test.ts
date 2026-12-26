import { afterEach, describe, expect, it, vi } from "vitest";
import { runRebootRecoveryPass } from "@/lib/sessions/managed/managedRebootRecoveryTurn";

function held<T>(value: T) {
	let release!: () => void;
	const promise = new Promise<T>((resolve) => {
		release = () => resolve(value);
	});
	return { promise, release };
}

afterEach(() => {
	vi.restoreAllMocks();
});

describe("unattended reboot recovery pass", () => {
	it("shares one pass between overlapping wakes", async () => {
		const pass = held(true);
		const converge = vi.fn(() => pass.promise);

		const first = runRebootRecoveryPass(converge);
		const second = runRebootRecoveryPass(converge);
		pass.release();

		await expect(Promise.all([first, second])).resolves.toEqual([true, true]);
		expect(converge).toHaveBeenCalledOnce();
		await expect(runRebootRecoveryPass(converge)).resolves.toBe(true);
		expect(converge).toHaveBeenCalledTimes(2);
	});

	it("logs a failed pass, and the next wake runs a new one", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const error = new Error("observation failed");
		const converge = vi
			.fn<() => Promise<boolean>>()
			.mockRejectedValueOnce(error)
			.mockResolvedValueOnce(false);

		await expect(runRebootRecoveryPass(converge)).resolves.toBe(false);
		expect(warn).toHaveBeenCalledWith("[automatic managed reboot recovery]", {
			error,
		});
		await expect(runRebootRecoveryPass(converge)).resolves.toBe(false);
		expect(converge).toHaveBeenCalledTimes(2);
	});
});
