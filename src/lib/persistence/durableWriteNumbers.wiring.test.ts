// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { durableWriteNumberKey } from "@/lib/persistence/durableWriteNumbers";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { subscribeDurableStoreChanged } from "@/lib/workspace/window/durableStoreBroadcast";

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
});

it("numbers the saves of every store that names no coordinator of its own", async () => {
	vi.stubGlobal("__TAURI_INTERNALS__", {});
	vi.stubGlobal("navigator", {
		locks: {
			request: (_name: string, _options: unknown, turn: () => unknown) => turn(),
		},
	});
	invoke.mockImplementation(async (_command: string, { shown }: { shown: number }) => shown + 1);
	const store = createReferenceAwareLocalStorage<{ kept: boolean }>();

	await store.transact("a-store", () => ({
		value: { version: 1, state: { kept: true } },
		result: undefined,
	}));

	expect(invoke.mock.calls).toEqual([
		["durable_write_take", { store: "a-store", shown: 0 }],
	]);
	expect(localStorage.getItem(durableWriteNumberKey("a-store"))).toBe("1");
	invoke.mockImplementation(async (_command: string, { shown }: { shown: number }) => shown);
	expect(await store.read("a-store", (current) => current?.state.kept)).toBe(true);
	expect(invoke).toHaveBeenLastCalledWith("durable_write_newest", {
		store: "a-store",
		shown: 1,
	});
});

it("lets a frequent look wait for the save another window's notice tells of", async () => {
	vi.stubGlobal("__TAURI_INTERNALS__", {});
	vi.stubGlobal("navigator", {
		locks: {
			request: (_name: string, _options: unknown, turn: () => unknown) => turn(),
		},
	});
	invoke.mockReset().mockImplementation(async (_command: string, { shown }: { shown: number }) => shown);
	const store = createReferenceAwareLocalStorage<{ kept: boolean }>();
	const kept = (current: { state: { kept: boolean } } | null) => current?.state.kept;
	let notice: (payload: unknown) => void = () => {};
	const stop = subscribeDurableStoreChanged("a-store", () => {}, {
		emitChanged: async () => {},
		listenChanged: async (listener) => {
			notice = listener;
			return () => {};
		},
		currentWindowLabel: () => "here",
	}, true);
	await Promise.resolve();
	await store.query("a-store", kept);
	// Its first look after it began to listen; then none without a notice.
	expect(invoke).toHaveBeenCalledOnce();
	await store.query("a-store", kept);
	notice({ source: "here", store: "a-store" });
	await store.query("a-store", kept);
	expect(invoke).toHaveBeenCalledOnce();
	notice({ source: "elsewhere", store: "a-store" });
	await store.query("a-store", kept);
	expect(invoke).toHaveBeenCalledTimes(2);
	stop();
});

// The Windows app lists its commands apart from the other desktops. A command
// it lacks fails quietly: every save there would go ahead without looking.
it.each(["src-tauri/src/lib.rs", "src-tauri/src/windows.rs"])(
	"finds the commands registered in %s",
	(file) => {
		const source = readFileSync(file, "utf8");
		const handler = source.slice(source.lastIndexOf("generate_handler!["));
		const used = readFileSync("src/lib/ipc/durableWrites.ts", "utf8").matchAll(
			/invoke<number>\("(\w+)"/g,
		);
		const commands = [...used].map(([, command]) => command);
		expect(commands).toHaveLength(3);
		for (const command of commands) {
			expect(handler).toContain(`durable_writes::${command},`);
		}
		expect(source).toContain("durable_writes::DurableWrites::default()");
	},
);
