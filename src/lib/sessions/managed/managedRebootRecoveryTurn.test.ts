import { afterEach, describe, expect, it, vi } from "vitest";
import {
	runExclusiveOfRebootRecovery,
	runRebootRecoveryPass,
} from "@/lib/sessions/managed/managedRebootRecoveryTurn";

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

describe("explicit recovery beside the unattended pass", () => {
	it("waits for a pass in flight, and holds the next pass until it settles", async () => {
		const pass = held(false);
		const converge = vi.fn(() => pass.promise);
		const order: string[] = [];

		const running = runRebootRecoveryPass(converge).then(() =>
			order.push("pass"),
		);
		let releaseExplicit!: () => void;
		const explicit = runExclusiveOfRebootRecovery(async () => {
			order.push("explicit started");
			await new Promise<void>((resolve) => {
				releaseExplicit = resolve;
			});
			order.push("explicit finished");
			return "report";
		});
		await Promise.resolve();
		expect(order).toEqual([]);
		pass.release();
		await vi.waitFor(() => expect(order).toEqual(["pass", "explicit started"]));

		const heldPass = runRebootRecoveryPass(converge);
		releaseExplicit();
		await expect(explicit).resolves.toBe("report");
		await heldPass;
		expect(converge).toHaveBeenCalledOnce();
		expect(order).toEqual(["pass", "explicit started", "explicit finished"]);
		await running;
	});

	it("a failed explicit recovery frees the next pass", async () => {
		const failure = new Error("restore failed");

		await expect(
			runExclusiveOfRebootRecovery(() => Promise.reject(failure)),
		).rejects.toBe(failure);
		const converge = vi.fn().mockResolvedValue(true);
		await expect(runRebootRecoveryPass(converge)).resolves.toBe(true);
		expect(converge).toHaveBeenCalledOnce();
	});
});
