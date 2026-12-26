// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { followDurableStore } from "@/lib/persistence/followDurableStore";
import type { DurableStoreBroadcastBackend } from "@/lib/workspace/window/durableStoreBroadcast";

const settled = () => new Promise((resolve) => setTimeout(resolve, 10));
/** The browser tells this window of a save under `key`. */
const savedUnder = (key: string) =>
	window.dispatchEvent(new StorageEvent("storage", { key }));

/** A store that is followed, with how often it was read again. */
async function followed(name: string, reread: () => Promise<void> = async () => {}) {
	const read = { times: 0 };
	const listeners = new Set<(payload: unknown) => void>();
	const app: DurableStoreBroadcastBackend = {
		emitChanged: async () => {},
		listenChanged: async (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		currentWindowLabel: () => "main",
	};
	const following = followDurableStore(
		name,
		() => {
			read.times++;
			return reread();
		},
		app,
	);
	// A store is read once when it starts to listen.
	await settled();
	expect(read.times).toBe(1);
	read.times = 0;
	return {
		...following,
		read,
		/** The app tells this window that another one saved `store`. */
		toldOf: (store: string) => {
			for (const listener of listeners) listener({ source: "another", store });
		},
	};
}

describe("followDurableStore", () => {
	it("reads again when the browser tells of a save under its name", async () => {
		const { read } = await followed("mine");
		savedUnder("another");
		await settled();
		expect(read.times).toBe(0);
		savedUnder("mine");
		await settled();
		expect(read.times).toBe(1);
	});

	it("reads again when the app tells of another window's save", async () => {
		const { read, toldOf } = await followed("told");
		toldOf("another");
		await settled();
		expect(read.times).toBe(0);
		toldOf("told");
		await settled();
		expect(read.times).toBe(1);
	});

	it("reads once for saves that come together, and once more when asked", async () => {
		const { read, toldOf, request } = await followed("together");
		savedUnder("together");
		toldOf("together");
		savedUnder("together");
		await settled();
		expect(read.times).toBe(1);
		request();
		await settled();
		expect(read.times).toBe(2);
	});

	it("goes on after a read that failed", async () => {
		const { read } = await followed("failing", () => Promise.reject(new Error("no turn")));
		savedUnder("failing");
		await settled();
		savedUnder("failing");
		await settled();
		expect(read.times).toBe(2);
	});

	it("reads no more once it is stopped", async () => {
		const { read, toldOf, request, stop } = await followed("stopped");
		stop();
		savedUnder("stopped");
		toldOf("stopped");
		request();
		await settled();
		expect(read.times).toBe(0);
	});
});
