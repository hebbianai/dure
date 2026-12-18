import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	DurableWriteCoordinator,
	type ExclusiveLockAuthority,
} from "@/lib/persistence/durableWriteCoordinator";
import {
	type DurableWriteNumberAuthority,
	DurableWriteNumbers,
	durableWriteNumberKey,
} from "@/lib/persistence/durableWriteNumbers";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

const STORE = "agent-ide";
/** For a test in which no turn may reach its limit, on however slow a machine. */
const NEVER_MS = 60_000;
/** For a test of the limit itself. */
const SOON_MS = 60;

/** The app process: what durable_writes.rs answers. */
class AppProcess implements DurableWriteNumberAuthority {
	readonly writes = new Map<string, number>();
	missed = 0;
	answers = true;
	private async answer<T>(value: () => T): Promise<T> {
		if (!this.answers) throw new Error("the app is gone");
		return value();
	}
	private raise(store: string, shown: number, by: number): number {
		const number = Math.max(this.writes.get(store) ?? 0, shown) + by;
		this.writes.set(store, number);
		return number;
	}
	take = (store: string, shown: number) =>
		this.answer(() => this.raise(store, shown, 1));
	newest = (store: string, shown: number) =>
		this.answer(() => this.raise(store, shown, 0));
	unseen = () => this.answer(() => ++this.missed);
}

/** One Web Lock for every window. */
class OneLock implements ExclusiveLockAuthority {
	private tail: Promise<unknown> = Promise.resolve();
	request<T>(_name: string, operation: () => Promise<T> | T): Promise<T> {
		const turn = this.tail.then(operation);
		this.tail = turn.catch(() => undefined);
		return turn;
	}
}

/** WebView storage as WebKit shares it: a window sees its own writes at once
 * and another's, in their order, a little later. */
class SharedStorage {
	private readonly views: Map<string, string>[] = [];
	/** While set, what the others wrote waits here instead. */
	held: (() => void)[] | undefined;
	constructor(private readonly lateMs: number) {}
	release() {
		for (const arrive of this.held ?? []) arrive();
		this.held = undefined;
	}
	open(from?: Map<string, string>) {
		const view = new Map(from);
		this.views.push(view);
		const write = (change: (view: Map<string, string>) => void) => {
			change(view);
			for (const other of this.views) {
				if (other === view) continue;
				if (this.held) this.held.push(() => change(other));
				else setTimeout(() => change(other), this.lateMs);
			}
		};
		return {
			view,
			getItem: (key: string) => view.get(key) ?? null,
			setItem: (key: string, value: string) =>
				write((each) => each.set(key, value)),
			removeItem: (key: string) => write((each) => each.delete(key)),
		};
	}
}

type State = { stats: { changes: number } };

const changesOf = (current: { state: State } | null) =>
	current?.state.stats.changes ?? 0;

function windows(
	count: number,
	{ numbered = true, waitMs = NEVER_MS }: { numbered?: boolean; waitMs?: number } = {},
) {
	const app = new AppProcess();
	const lock = new OneLock();
	const shared = new SharedStorage(4);
	const limit = { waitMs };
	const open = () => {
		const storage = shared.open();
		const numbers = numbered
			? new DurableWriteNumbers({
					authority: () => app,
					storage: () => storage,
					get waitMs() {
						return limit.waitMs;
					},
				})
			: undefined;
		const coordinator = new DurableWriteCoordinator(lock, numbers);
		const store = createReferenceAwareLocalStorage<State>({
			coordinator,
			storage,
		});
		return {
			storage,
			coordinator,
			change: () =>
				store.transact(STORE, (current) => {
					const changes = (current?.state.stats.changes ?? 0) + 1;
					return {
						value: { version: 1, state: { stats: { changes } } },
						result: changes,
					};
				}),
			numbers,
			glance: () => store.query(STORE, changesOf),
			changes: () =>
				store.read(STORE, (current) => current?.state.stats.changes ?? 0),
			number: () => storage.getItem(durableWriteNumberKey(STORE)),
		};
	};
	return { app, shared, limit, windows: Array.from({ length: count }, open) };
}

describe("durable write numbers", () => {
	let warn: ReturnType<typeof vi.spyOn>;
	beforeEach(() => {
		warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	});
	afterEach(() => {
		warn.mockRestore();
	});

	it("keeps every change of windows that write right after each other", async () => {
		const each = 30;
		const race = async (opened: ReturnType<typeof windows>) => {
			await Promise.all(
				opened.windows.map(async ({ change }) => {
					for (let turn = 0; turn < each; turn += 1) await change();
				}),
			);
			await new Promise((resolve) => setTimeout(resolve, 20));
			return opened.windows[0]?.changes();
		};
		// The lock alone, as before: the windows write over each other.
		expect(await race(windows(3, { numbered: false }))).toBeLessThan(3 * each);

		const numbered = windows(3);
		expect(await race(numbered)).toBe(3 * each);
		expect(numbered.app.missed).toBe(0);
		expect(warn).not.toHaveBeenCalled();
	});

	it("shows a reading turn the newest write, without taking a number for it", async () => {
		const { app, windows: [a, b] } = windows(2);
		await a?.change();
		await a?.change();
		expect(await b?.changes()).toBe(2);
		expect(app.writes.get(STORE)).toBe(2);
	});

	it("asks the app for a frequent look only once another window has saved", async () => {
		const { app, windows: [a, b] } = windows(2);
		const newest = vi.spyOn(app, "newest");
		for (let look = 0; look < 5; look += 1) expect(await b?.glance()).toBe(0);
		await a?.change();
		// Not heard of yet, so this look can miss it: the notice brings another.
		expect(await b?.glance()).toBe(0);
		expect(newest).not.toHaveBeenCalled();

		b?.numbers?.hear(STORE);
		for (let look = 0; look < 5; look += 1) expect(await b?.glance()).toBe(1);
		expect(newest).toHaveBeenCalledOnce();
		expect(app.writes.get(STORE)).toBe(1);
	});

	it("does not make the next turn wait for one that failed or stored nothing", async () => {
		const { app, windows: [a, b] } = windows(2);
		await expect(
			a?.coordinator.run(STORE, () => {
				throw new Error("refused");
			}),
		).rejects.toThrow("refused");
		await a?.coordinator.run(STORE, () => undefined);
		expect(await b?.change()).toBe(1);
		expect(b?.number()).toBe("3");
		expect(app.missed).toBe(0);
	});

	it("goes ahead after a window that reserved its number and was gone, once", async () => {
		const { app, windows: [a, b] } = windows(2, { waitMs: SOON_MS });
		await a?.change();
		// Reserved, never written: the window died in between.
		await app.take(STORE, 1);
		const started = performance.now();
		expect(await b?.change()).toBe(2);
		expect(performance.now() - started).toBeGreaterThanOrEqual(SOON_MS - 5);
		expect(app.missed).toBe(1);
		expect(warn).toHaveBeenCalledOnce();
	});

	it("waits only once for a number that never comes", async () => {
		const { app, windows: [a, b] } = windows(2, { waitMs: SOON_MS });
		await a?.change();
		await app.take(STORE, 1);
		expect(await b?.changes()).toBe(1);
		expect(app.missed).toBe(1);
		// The window knows now; reading again costs it nothing.
		for (let read = 0; read < 3; read += 1) await b?.changes();
		expect(app.missed).toBe(1);
	});

	it.each(["changes", "glance"] as const)(
		"keeps a write that shows only after a %s has given up on it",
		async (look) => {
			const { app, shared, limit, windows: [a, b] } = windows(2, { waitMs: SOON_MS });
			shared.held = [];
			await a?.change();
			b?.numbers?.hear(STORE);
			expect(await b?.[look]()).toBe(0);
			expect(app.missed).toBe(1);

			// The save must wait for it all the same.
			limit.waitMs = NEVER_MS;
			const saved = b?.change();
			await new Promise((resolve) => setTimeout(resolve, 20));
			shared.release();
			expect(await saved).toBe(2);
			expect(app.missed).toBe(1);
		},
	);

	it("does not wait for its own write when its number could not be stored", async () => {
		const { app, windows: [a] } = windows(1);
		if (!a) throw new Error("expected a window");
		const { setItem } = a.storage;
		a.storage.setItem = (key, text) => {
			if (key === durableWriteNumberKey(STORE)) throw new Error("storage is full");
			setItem(key, text);
		};
		expect([await a.change(), await a.change(), await a.change()]).toEqual([1, 2, 3]);
		expect(a.number()).toBeNull();
		expect(app.missed).toBe(0);
	});

	it("does not fall behind a write the app never heard of", async () => {
		const { app, windows: [a, b] } = windows(2);
		await a?.change();
		// The app does not answer: the window saves all the same, and counts on.
		app.answers = false;
		expect(await a?.change()).toBe(2);
		expect(a?.number()).toBe("2");
		app.answers = true;
		// The window that wrote it goes on from there, and so the other waits.
		expect(app.writes.get(STORE)).toBe(1);
		expect(await a?.change()).toBe(3);
		expect(await b?.change()).toBe(4);
		expect(b?.number()).toBe("4");

		// The other order: the window that only reads passes the number on.
		app.answers = false;
		expect(await a?.change()).toBeGreaterThan(0);
		const behind = Number(a?.number());
		app.answers = true;
		await a?.changes();
		expect(app.writes.get(STORE)).toBe(behind);
		await b?.change();
		expect(Number(b?.number())).toBe(behind + 1);
	});

	it("goes on from the stored number when the app starts again", async () => {
		const { app, windows: [a, b] } = windows(2);
		await a?.change();
		await a?.change();
		await b?.changes();
		app.writes.clear();
		expect(await b?.change()).toBe(3);
		expect(b?.number()).toBe("3");
		expect(app.missed).toBe(0);
	});

	it("does not wait for an app that never answers longer than its limit", async () => {
		const { app, windows: [a] } = windows(1, { waitMs: SOON_MS });
		app.take = () => new Promise(() => {});
		app.unseen = async () => ++app.missed;
		vi.useFakeTimers();
		try {
			let changed: number | undefined;
			void a?.change().then((changes) => {
				changed = changes;
			});
			await vi.advanceTimersByTimeAsync(SOON_MS - 1);
			expect(changed).toBeUndefined();
			await vi.advanceTimersByTimeAsync(1);
			expect(changed).toBe(1);
		} finally {
			vi.useRealTimers();
		}
		expect(a?.number()).toBe("1");
		await vi.waitFor(() => expect(app.missed).toBe(1));
	});

	it("says it the first time and at every tenfold", async () => {
		const { app, windows: [a] } = windows(1);
		app.take = async () => {
			throw new Error("no number");
		};
		for (let turn = 0; turn < 25; turn += 1) await a?.change();
		await vi.waitFor(() => expect(app.missed).toBe(25));
		expect(warn.mock.calls.map(([line]: unknown[]) => line)).toEqual([
			expect.stringContaining("(1 since the app started)"),
			expect.stringContaining("(10 since the app started)"),
		]);
	});

	it("says it once when the app cannot count either", async () => {
		const { app, windows: [a] } = windows(1);
		app.answers = false;
		for (let turn = 0; turn < 12; turn += 1) await a?.change();
		await vi.waitFor(() => expect(warn).toHaveBeenCalled());
		expect(warn).toHaveBeenCalledOnce();
		expect(warn.mock.calls[0]?.[0]).toContain("the app did not answer");
	});

	it("stores no number outside the app", async () => {
		const storage = new SharedStorage(0).open();
		const coordinator = new DurableWriteCoordinator(
			new OneLock(),
			new DurableWriteNumbers({ authority: () => undefined, storage: () => storage }),
		);
		await coordinator.run(STORE, () => storage.setItem(STORE, "text"));
		expect([...storage.view.keys()]).toEqual([STORE]);
	});
});
