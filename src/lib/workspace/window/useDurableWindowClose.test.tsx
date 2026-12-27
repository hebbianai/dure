// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { dismissShownToasts, shownToasts } from "@/test/shownToasts";
import { useDurableWindowClose } from "./useDurableWindowClose";

type CloseRequest = { preventDefault: () => void };
const native = vi.hoisted(() => ({
	closeRequested: undefined as
		| undefined
		| ((event: CloseRequest) => Promise<void>),
	/** What this window hears from the app, by event name. */
	heard: new Map<string, () => void>(),
	close: vi.fn(async () => {}),
	settle: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({
		close: native.close,
		onCloseRequested: async (
			handler: (event: CloseRequest) => Promise<void>,
		) => {
			native.closeRequested = handler;
			return () => {
				native.closeRequested = undefined;
			};
		},
	}),
}));
vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (event: string, handler: () => void) => {
		native.heard.set(event, handler);
		return () => {
			native.heard.delete(event);
		};
	},
}));
vi.mock("@/lib/persistence/durableAppStateSettlement", () => ({
	settleDurableAppState: native.settle,
}));

const QUITTING = "dure://app/quitting";

afterEach(() => {
	cleanup();
	native.closeRequested = undefined;
	native.heard.clear();
	native.close.mockClear();
	native.settle.mockClear();
	dismissShownToasts();
});

/** A window whose root is up: it hears its close requests and the app. */
async function windowThat(stays: () => boolean) {
	const root = renderHook(() => useDurableWindowClose({ stays }));
	await vi.waitFor(() => {
		expect(native.closeRequested).toBeDefined();
		expect(native.heard.has(QUITTING)).toBe(true);
	});
	return root;
}
const askToClose = () => native.closeRequested?.({ preventDefault: vi.fn() });

it("keeps the window open, with nothing said, when it says it stays", async () => {
	await windowThat(() => true);
	await askToClose();
	expect(native.settle).not.toHaveBeenCalled();
	expect(native.close).not.toHaveBeenCalled();
	expect(shownToasts()).toEqual([]);
});

it("closes that window all the same once the app says it is quitting", async () => {
	await windowThat(() => true);
	native.heard.get(QUITTING)?.();
	await askToClose();
	expect(native.settle).toHaveBeenCalledOnce();
	expect(native.close).toHaveBeenCalledOnce();
});

it("hears the event the desktop sends before a quit closes the windows", () => {
	const desktop = readFileSync("src-tauri/src/durable_window_exit.rs", "utf8");
	expect(desktop).toContain(`const APP_QUITTING_EVENT: &str = "${QUITTING}";`);
});

it("stops hearing the app when the window's root is gone", async () => {
	const root = await windowThat(() => false);
	root.unmount();
	await vi.waitFor(() => {
		expect(native.heard.size).toBe(0);
		expect(native.closeRequested).toBeUndefined();
	});
});
