// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { createStore } from "zustand";
import { persist } from "zustand/middleware";
import { DurableWriteCoordinator, type ExclusiveLockAuthority } from "@/lib/persistence/durableWriteCoordinator";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

const immediateAuthority: ExclusiveLockAuthority = {
	request: (_name, operation) => Promise.resolve().then(operation),
};

class MemoryStorage {
	readonly values = new Map<string, string>();
	getItem(key: string): string | null {
		return this.values.get(key) ?? null;
	}
	setItem(key: string, value: string): void {
		this.values.set(key, value);
	}
	removeItem(key: string): void {
		this.values.delete(key);
	}
}

type Prefs = { theme: string };

/** What a store in the window at `url` holds, and what is saved, after it
 * changed, reconciled and ran a transaction. */
async function afterWrites(url: string) {
	window.history.replaceState(null, "", url);
	Object.assign(window, { __TAURI_INTERNALS__: {} });
	const storage = new MemoryStorage();
	storage.values.set("prefs", JSON.stringify({ version: 1, state: { theme: "dark" } }));
	const durable = createReferenceAwareLocalStorage<Prefs>({
		coordinator: new DurableWriteCoordinator(immediateAuthority),
		storage,
	});
	const store = createStore<Prefs>()(persist(() => ({ theme: "light" }), { name: "prefs", version: 1, storage: durable }));
	const read = store.getState().theme;
	store.setState({ theme: "system" });
	await durable.flush();
	await durable.reconcile("prefs");
	await durable.transact("prefs", () => ({ value: { version: 1, state: { theme: "light" } }, result: undefined }));
	await durable.flush();
	return {
		read,
		held: store.getState().theme,
		saved: JSON.parse(storage.values.get("prefs") ?? "null")?.state.theme,
		keys: [...storage.values.keys()],
	};
}

afterEach(() => {
	window.history.replaceState(null, "", "/");
	Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
});

describe("durable storage in the quick message box's window (#3098)", () => {
	it("reads what the app saved and commits nothing back", async () => {
		expect(await afterWrites("/?quickMessage=1")).toEqual({
			read: "dark",
			held: "system",
			saved: "dark",
			keys: ["prefs"],
		});
	});

	it("still commits from a full window", async () => {
		expect((await afterWrites("/")).saved).toBe("light");
	});
});
