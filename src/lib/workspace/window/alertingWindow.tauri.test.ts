import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	own: "win-100-0",
	labels: ["win-100-0"] as string[],
	listeners: new Map<string, () => void>(),
	unlisten: vi.fn(),
	refused: undefined as string | undefined,
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: mocks.own }),
	getAllWebviewWindows: async () => mocks.labels.map((label) => ({ label })),
}));
vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (event: string, handler: () => void) => {
		if (event === mocks.refused) throw new Error(`${event} refused`);
		mocks.listeners.set(event, handler);
		return () => {
			mocks.listeners.delete(event);
			mocks.unlisten(event);
		};
	},
}));

import { whileAlertingWindow } from "@/lib/workspace/window/alertingWindow";

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
	mocks.labels = ["main", "win-100-0"];
	mocks.listeners.clear();
	mocks.unlisten.mockClear();
	mocks.refused = undefined;
});

describe("whileAlertingWindow over Tauri's windows", () => {
	it("asks again when a window is created or destroyed, and lets go of every event", async () => {
		const start = vi.fn(() => () => undefined);
		const stop = whileAlertingWindow(start);
		await flush();
		expect([...mocks.listeners.keys()].sort()).toEqual([
			"tauri://destroyed",
			"tauri://webview-created",
			"tauri://window-created",
		]);
		expect(start).not.toHaveBeenCalled();

		mocks.labels = ["win-100-0"];
		mocks.listeners.get("tauri://destroyed")?.();
		await flush();
		expect(start).toHaveBeenCalledWith("stand-in");

		stop();
		expect(mocks.listeners.size).toBe(0);
		expect(mocks.unlisten).toHaveBeenCalledTimes(3);
	});

	it("lets go of the events it got when one cannot be heard", async () => {
		const report = vi
			.spyOn(console, "error")
			.mockImplementation(() => undefined);
		mocks.refused = "tauri://webview-created";
		const stop = whileAlertingWindow(() => () => undefined);
		await flush();
		expect(mocks.listeners.size).toBe(0);
		expect(mocks.unlisten).toHaveBeenCalledTimes(2);
		expect(report).toHaveBeenCalledWith(
			"[alerting window] cannot follow windows",
			expect.any(Error),
		);
		stop();
		report.mockRestore();
	});
});
