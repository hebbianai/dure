// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { followDurableStore } from "@/lib/persistence/followDurableStore";
import type { DurableStoreBroadcastBackend } from "@/lib/workspace/window/durableStoreBroadcast";

const settled = () => new Promise((resolve) => setTimeout(resolve, 10));
/** The browser tells this window of a save under `key`. */
const savedUnder = (key: string) =>
	window.dispatchEvent(new StorageEvent("storage", { key }));

/** A store that follows, with what it was asked in order. `pendingIds` are the
 *  answers to "is a change of this window still on its way", none meaning no. */
async function followed(name: string, merge: () => Promise<void> = async () => {}) {
	const steps: string[] = [];
	const pendingIds: number[] = [];
	const listeners: ((payload: unknown) => void)[] = [];
	const app: DurableStoreBroadcastBackend = {
		emitChanged: async () => {},
		listenChanged: async (listener) => {
			listeners.push(listener);
			return () => {};
		},
		currentWindowLabel: () => "main",
	};
	followDurableStore(
		name,
		{
			reconcile: async () => {
				steps.push("merge");
				await merge();
			},
			pendingProjectionId: () => pendingIds.shift() ?? null,
		},
		() => steps.push("read"),
		app,
	);
	// A store reads once when it starts to listen.
	await settled();
	steps.length = 0;
	return {
		steps,
		pendingIds,
		/** The app tells this window that another one saved `store`. */
		toldOf: (store: string) => {
			for (const listener of listeners) listener({ source: "another", store });
		},
	};
}

describe("followDurableStore", () => {
	it("reads again when the browser tells of a save under its name, this window's changes merged first", async () => {
		const { steps } = await followed("mine");
		savedUnder("another");
		await settled();
		expect(steps).toEqual([]);
		savedUnder("mine");
		await settled();
		expect(steps).toEqual(["merge", "read"]);
	});

	it("reads again when the app tells of another window's save", async () => {
		const { steps, toldOf } = await followed("told");
		toldOf("another");
		await settled();
		expect(steps).toEqual([]);
		toldOf("told");
		await settled();
		expect(steps).toEqual(["merge", "read"]);
	});

	it("reads once for saves that come together", async () => {
		const { steps, toldOf } = await followed("together");
		savedUnder("together");
		toldOf("together");
		savedUnder("together");
		await settled();
		expect(steps).toEqual(["merge", "read"]);
	});

	it("merges again what this window changed while a merge ran, and only then reads", async () => {
		const { steps, pendingIds } = await followed("busy");
		pendingIds.push(7);
		savedUnder("busy");
		await settled();
		expect(steps).toEqual(["merge", "merge", "read"]);
	});

	it("reads all the same when a change of this window cannot be saved", async () => {
		const { steps, pendingIds } = await followed("stuck");
		pendingIds.push(7, 7, 7, 7);
		savedUnder("stuck");
		await settled();
		expect(steps).toEqual(["merge", "merge", "read"]);
	});

	it("leaves this window as it is when the merge fails", async () => {
		const { steps } = await followed("failing", () => Promise.reject(new Error("no turn")));
		savedUnder("failing");
		await settled();
		expect(steps).toEqual(["merge"]);
	});
});
