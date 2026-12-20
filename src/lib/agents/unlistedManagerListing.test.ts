import { describe, expect, it, vi } from "vitest";
import {
	installUnlistedManagerListing,
	type UnlistedManagerListingDependencies,
} from "./unlistedManagerListing";

function harness(list: UnlistedManagerListingDependencies["list"]) {
	let managers: readonly string[] = [];
	let listener: (() => void) | undefined;
	let now = 0;
	const deps = {
		readManagers: () => managers,
		subscribe: vi.fn((next: () => void) => {
			listener = next;
			return () => {
				listener = undefined;
			};
		}),
		list: vi.fn(list),
		now: () => now,
	};
	return {
		deps,
		/** The Agent list changed, and the forest names these managers now. */
		change(next: readonly string[]) {
			managers = next;
			listener?.();
		},
		at(ms: number) {
			now = ms;
		},
		listening: () => listener !== undefined,
	};
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("installUnlistedManagerListing", () => {
	it("lists each manager the forest names, once it is named", async () => {
		const h = harness(async () => true);
		h.change(["area-lead"]);
		installUnlistedManagerListing(h.deps);
		await settle();
		expect(h.deps.list).toHaveBeenCalledWith("area-lead");
		h.change(["chat-lead"]);
		await settle();
		expect(h.deps.list.mock.calls).toEqual([["area-lead"], ["chat-lead"]]);
	});

	it("asks once while a listing is on its way", async () => {
		let finish: (listed: boolean) => void = () => undefined;
		const h = harness(() => new Promise<boolean>((resolve) => (finish = resolve)));
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		h.change(["area-lead"]);
		expect(h.deps.list).toHaveBeenCalledOnce();
		finish(true);
		await settle();
	});

	it("asks again for one it couldn't list after a wait that doubles, up to sixteen minutes", async () => {
		const h = harness(async () => false);
		installUnlistedManagerListing(h.deps);
		h.change(["gone-lead"]);
		await settle();
		const asked = () => h.deps.list.mock.calls.length;
		// Due after one minute, then two, four, eight, sixteen, sixteen.
		let at = 0;
		for (const wait of [60_000, 120_000, 240_000, 480_000, 960_000, 960_000]) {
			const before = asked();
			h.at(at + wait - 1);
			h.change(["gone-lead"]);
			await settle();
			expect(asked()).toBe(before);
			at += wait;
			h.at(at);
			h.change(["gone-lead"]);
			await settle();
			expect(asked()).toBe(before + 1);
		}
	});

	it("waits after a failed read as after a manager it couldn't list", async () => {
		const h = harness(async () => {
			throw new Error("backend unavailable");
		});
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).toHaveBeenCalledOnce();
		h.at(60_000);
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(2);
	});

	it("stops following the Agent list once stopped", async () => {
		const h = harness(async () => false);
		const stop = installUnlistedManagerListing(h.deps);
		stop();
		expect(h.listening()).toBe(false);
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).not.toHaveBeenCalled();
	});
});
