import {
	countUnseenDurableWrite,
	newestDurableWrite,
	takeDurableWrite,
} from "@/lib/ipc/durableWrites";
import {
	clientStorage,
	flushClientStorage,
	isNativeClientStorageActive,
	syncClientStorageFromNative,
} from "@/lib/persistence/clientStorage";

/** The one process every window talks to, which knows the newest write. */
export interface DurableWriteNumberAuthority {
	/** Reserves the number of this turn's write. */
	take(store: string, shown: number): Promise<number>;
	/** The newest write's number, for a turn that only reads. */
	newest(store: string, shown: number): Promise<number>;
	/** Counts a turn that could not see the newest write. */
	unseen(store: string): Promise<number>;
}

/** What a turn does with the stored text. A `glance` is a read so frequent that
 * it asks the app only after another window's save was heard of. */
export type DurableTurn = "write" | "read" | "glance";

interface DurableWriteNumbersOptions {
	/** `undefined` outside the app, where one page is all there is. */
	readonly authority: () => DurableWriteNumberAuthority | undefined;
	readonly storage?: () => Pick<Storage, "getItem" | "setItem">;
	readonly waitMs?: number;
}

/** The app's answer and the write it names each come within milliseconds. A
 * turn that has waited this long goes ahead: a save with a small risk is
 * better than none. */
const WAIT_MS = 2_000;
/** How long a wait looks again at every turn of the event loop. WebKit shows
 * another window's write within a few milliseconds. */
const EAGER_MS = 50;

export const durableWriteNumberKey = (store: string) => `${store}:write-number`;

/** A task of its own that no hidden window delays, as it would a timer. */
const nextTask = () =>
	new Promise<void>((resolve) => {
		const channel = new MessageChannel();
		channel.port1.onmessage = () => {
			channel.port1.close();
			resolve();
		};
		channel.port2.postMessage(0);
	});
const pause = (ms: number) =>
	new Promise<void>((resolve) => setTimeout(resolve, ms));

/** The app's number, or `undefined` when it gives none in time. */
const answered = (asked: Promise<unknown>, ms: number) =>
	new Promise<number | undefined>((resolve) => {
		const late = setTimeout(resolve, ms, undefined);
		const settle = (answer?: unknown) => {
			clearTimeout(late);
			resolve(Number.isSafeInteger(answer) ? (answer as number) : undefined);
		};
		asked.then(settle, () => settle());
	});

/**
 * Lets a window take its turn at a shared store only once it sees the newest
 * write to it.
 *
 * The Web Lock orders the windows' turns, but WebKit can grant a window the
 * lock before it shows that window the write of the turn before. It would then
 * change the older text and write that change over the newer one (#2561). So
 * every writing turn has a number, reserved with the app before it writes and
 * stored after its text. A window's writes show in their order: where the
 * number shows, so does the text.
 */
export class DurableWriteNumbers {
	/** The number of this window's last write to a store, which it sees at once. */
	private readonly own = new Map<string, number>();
	/** The number this window has given up looking for. Only a turn that reads
	 * goes by it: the write may still show, and must not be written over. */
	private readonly givenUp = new Map<string, number>();
	private readonly unanswered = new Set<string>();
	/** Stores another window has saved since this one last looked. */
	private readonly heard = new Set<string>();

	constructor(private readonly options: DurableWriteNumbersOptions) {}

	/** Another window said it has saved `store`. */
	hear(store: string): void {
		this.heard.add(store);
	}

	/** Waits for the newest write of `store`. Resolves with what a writing turn
	 * calls once it has written, or failed to. */
	async open(
		store: string,
		turn: DurableTurn,
	): Promise<() => Promise<void> | void> {
		if (!this.options.storage && isNativeClientStorageActive()) {
			if (turn === "glance" && !this.heard.has(store)) return () => {};
			this.heard.delete(store);
			await syncClientStorageFromNative();
			return turn === "write" ? () => flushClientStorage(store) : () => {};
		}
		const authority = this.options.authority();
		if (!authority) return () => {};
		if (turn === "glance" && !this.heard.has(store)) return () => {};
		this.heard.delete(store);
		const waitMs = this.options.waitMs ?? WAIT_MS;
		const deadline = performance.now() + waitMs;
		const shown = this.shown(store);
		const writes = turn === "write";
		const number = await answered(
			writes ? authority.take(store, shown) : authority.newest(store, shown),
			waitMs,
		);
		const newest = number === undefined ? undefined : number - (writes ? 1 : 0);
		const known = Math.max(
			this.own.get(store) ?? 0,
			writes ? 0 : (this.givenUp.get(store) ?? 0),
		);
		if (
			newest === undefined ||
			(newest > known && !(await this.sees(store, newest, deadline)))
		) {
			if (newest !== undefined) this.givenUp.set(store, newest);
			void this.reportUnseen(store, authority);
		}
		return writes ? () => this.show(store, number) : () => {};
	}

	private async sees(
		store: string,
		number: number,
		deadline: number,
	): Promise<boolean> {
		const eager = performance.now() + EAGER_MS;
		while (this.shown(store) < number) {
			const now = performance.now();
			if (now >= deadline) return false;
			await (now < eager ? nextTask() : pause(10));
		}
		return true;
	}

	private storage() {
		return this.options.storage?.() ?? clientStorage;
	}

	private shown(store: string): number {
		try {
			const number = Number(
				this.storage().getItem(durableWriteNumberKey(store)),
			);
			return Number.isSafeInteger(number) && number > 0 ? number : 0;
		} catch {
			return 0;
		}
	}

	/** Without a number from the app the turn counts on from what it sees, so a
	 * window that shows its write later still knows it is newer. */
	private show(store: string, number: number | undefined): void {
		if (number !== undefined) this.own.set(store, number);
		try {
			this.storage().setItem(
				durableWriteNumberKey(store),
				String(number ?? this.shown(store) + 1),
			);
		} catch {
			// The text was stored or refused on its own. Another window's next turn
			// waits for this number and then goes ahead.
		}
	}

	/** Says it the first time since the app started, then at 10, 100 and so on,
	 * counted over every window; without a count, once for each store. */
	private async reportUnseen(
		store: string,
		authority: DurableWriteNumberAuthority,
	): Promise<void> {
		const count = await answered(authority.unseen(store), WAIT_MS);
		if (count === undefined) {
			if (this.unanswered.has(store)) return;
			this.unanswered.add(store);
		} else if (!/^10*$/.test(String(count))) return;
		console.warn(
			`[persistStorage] ${store}: a window went ahead without seeing the newest write (${count ?? "the app did not answer"}${count === undefined ? "" : " since the app started"})`,
		);
	}
}

const app: DurableWriteNumberAuthority = {
	take: takeDurableWrite,
	newest: newestDurableWrite,
	unseen: countUnseenDurableWrite,
};

export const durableWriteNumbers = new DurableWriteNumbers({
	authority: () => ("__TAURI_INTERNALS__" in globalThis ? app : undefined),
});
