// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	emitted: [] as Array<{ event: string; payload: unknown }>,
}));

vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (
		event: string,
		listener: (event: { payload: unknown }) => void,
	) => {
		native.listeners.set(event, listener);
		return () => native.listeners.delete(event);
	},
	emitWhenReady: async (event: string, payload: unknown) => {
		native.emitted.push({ event, payload });
	},
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/event", () => ({ emitTo: async () => {} }));

import {
	beginHmuxPaneRecovery,
	getHmuxPaneHealth,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { startWindowSync } from "@/lib/workspace/window/windows";
import { durableAppStorage } from "@/store";

const RECOVERIES = "dure://pane/mirrored-recoveries";
const recovery = {
	paneHealthId: "space:agent:one",
	recoveryId: "recovery-1",
	reason: "automatic_reboot_recovery",
	running: true,
};

afterEach(async () => {
	window.history.replaceState(null, "", "/");
	await durableAppStorage.flush();
});

it("publishes pane recoveries from the main window", async () => {
	const stop = startWindowSync();
	const running = beginHmuxPaneRecovery("space:agent:main", "reboot");
	await vi.waitFor(() =>
		expect(native.emitted).toContainEqual({
			event: RECOVERIES,
			payload: [
				expect.objectContaining({
					paneHealthId: "space:agent:main",
					reason: "reboot",
					running: true,
				}),
			],
		}),
	);
	running.end();
	stop();
});

it.each(["?desktop=space", "?popout=space"])(
	"shows the main window's pane recoveries in the window %s",
	async (search) => {
		window.history.replaceState(null, "", `/${search}`);
		const stop = startWindowSync();
		native.listeners.get(RECOVERIES)?.({ payload: [recovery] });
		expect(getHmuxPaneHealth(recovery.paneHealthId)).toMatchObject({
			state: "recovering",
			reason: recovery.reason,
		});
		stop();
		expect(getHmuxPaneHealth(recovery.paneHealthId)).toBeUndefined();
	},
);
