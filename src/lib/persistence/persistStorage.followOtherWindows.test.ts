// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { followOtherWindows } from "@/lib/persistence/persistStorage";

/** Another window saved something under `key`. */
const saved = (key: string) =>
	window.dispatchEvent(new StorageEvent("storage", { key }));
const aMoment = () => new Promise((resolve) => setTimeout(resolve, 10));

describe("followOtherWindows", () => {
	it("merges this window's own write first, then reads what was saved, for its own name only", async () => {
		const steps: string[] = [];
		followOtherWindows(
			"mine",
			{ reconcile: async (name) => void steps.push(`merge ${name}`) },
			() => steps.push("read"),
		);
		saved("another");
		await aMoment();
		expect(steps).toEqual([]);
		saved("mine");
		await vi.waitFor(() => expect(steps).toEqual(["merge mine", "read"]));
	});

	it("leaves this window as it is when the merge fails", async () => {
		const read = vi.fn();
		followOtherWindows(
			"failing",
			{ reconcile: () => Promise.reject(new Error("no turn")) },
			read,
		);
		saved("failing");
		await aMoment();
		expect(read).not.toHaveBeenCalled();
	});
});
