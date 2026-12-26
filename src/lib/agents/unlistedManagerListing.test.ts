import { describe, expect, it, vi } from "vitest";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import type { FailedStart } from "@/lib/work/failedStart";
import {
	installUnlistedManagerListing,
	type UnlistedManagerListingDependencies,
} from "./unlistedManagerListing";

function harness(list: UnlistedManagerListingDependencies["list"]) {
	let managers: readonly string[] = [];
	let listener: (() => void) | undefined;
	let now = 0;
	/** The one pending timeout: when it is due and what it runs. */
	let pending: { at: number; run: () => void } | undefined;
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
		setTimeout: vi.fn((run: () => void, delayMs: number) => {
			pending = { at: now + delayMs, run };
			return 1 as unknown as ReturnType<typeof setTimeout>;
		}),
		clearTimeout: vi.fn(() => {
			pending = undefined;
		}),
	};
	return {
		deps,
		/** When the pending timeout is due, if one is. */
		pendingAt: () => pending?.at,
		/** Time passes until the pending timeout is due, and it runs. */
		fire() {
			const due = pending;
			if (!due) throw new Error("no timeout pending");
			now = due.at;
			pending = undefined;
			due.run();
		},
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
	it("shares the listing wait, retires an ended child and clears a sign-in when the start changes", async () => {
		let announce = (_children: ReadonlyMap<string, string>) => {};
		let changing = true;
		const h = harness(async (id, scope) => {
			if (!changing) scope?.child?.absent(id === "ended" ? "ended" : "unmanaged");
			return false;
		});
		const failed = { name: "Review", agentId: "child", login: { provider: "codex" }, onlyRemove: true } as FailedStart;
		const start = vi.fn().mockResolvedValue({ is: "failed", start: failed });
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => { announce = tell; });
		announce(new Map([["ended", "local"], ["child", "server"]]));
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		changing = false;
		h.fire();
		await settle();
		expect(start).toHaveBeenCalledExactlyOnceWith("server", "child");
		expect(useFailedStarts.getState().starts.get("server\nchild")).toMatchObject(failed);
		expect(h.pendingAt()).toBeUndefined();
		announce(new Map());
		expect(useFailedStarts.getState().starts.has("server\nchild")).toBe(false);
		stop();
	});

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

	it("asks again when the wait ends, though the Agent list stays the same", async () => {
		let listed = false;
		const h = harness(async () => listed);
		h.change(["area-lead"]);
		installUnlistedManagerListing(h.deps);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		h.fire();
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(2);
		expect(h.pendingAt()).toBe(60_000 + 120_000);
		listed = true;
		h.fire();
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(3);
		// Listed: nothing waits, so no timeout runs.
		expect(h.pendingAt()).toBeUndefined();
	});

	it("drops the wait of a manager the forest no longer names", async () => {
		const h = harness(async () => false);
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		// Listed some other way, as by dure runs open.
		h.change([]);
		expect(h.pendingAt()).toBeUndefined();
	});

	it("stops its timeout once stopped", async () => {
		const h = harness(async () => false);
		const stop = installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		stop();
		expect(h.pendingAt()).toBeUndefined();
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
