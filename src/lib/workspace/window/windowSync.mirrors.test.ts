// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";

type Listener = (event: { payload: unknown }) => void;
const native = vi.hoisted(() => ({
	listeners: new Map<string, { listener: Listener; target?: unknown }>(),
	emitted: [] as Array<{ event: string; payload: unknown }>,
	emitTo: vi.fn(async () => {}),
}));

vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (
		event: string,
		listener: Listener,
		options?: { target?: unknown },
	) => {
		native.listeners.set(event, { listener, target: options?.target });
		return () => native.listeners.delete(event);
	},
	emitWhenReady: async (event: string, payload: unknown) => {
		native.emitted.push({ event, payload });
	},
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/event", () => ({ emitTo: native.emitTo }));

import {
	beginHmuxPaneRecovery,
	getHmuxPaneHealth,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { startWindowSync } from "@/lib/workspace/window/windows";
import { durableAppStorage } from "@/store";

const RUNTIME = "dure://agent-session/mirrored-runtime";
const RECOVERIES = "dure://pane/mirrored-recoveries";
const MAIN_WINDOW = { kind: "WebviewWindow", label: "main" };
const recovery = {
	paneHealthId: "space:agent:one",
	recoveryId: "recovery-1",
	reason: "automatic_reboot_recovery",
	running: true,
};

beforeEach(() => {
	native.listeners.clear();
	native.emitted.length = 0;
	native.emitTo.mockClear();
});
afterEach(async () => {
	window.history.replaceState(null, "", "/");
	await durableAppStorage.flush();
});

it("publishes what only the main window knows", async () => {
	const stop = startWindowSync();
	const running = beginHmuxPaneRecovery("space:agent:main", "reboot");
	await vi.waitFor(() =>
		expect(native.emitted).toEqual(
			expect.arrayContaining([
				{ event: RUNTIME, payload: { observed: [], exitedAgentIds: [] } },
				{
					event: RECOVERIES,
					payload: [
						expect.objectContaining({
							paneHealthId: "space:agent:main",
							reason: "reboot",
							running: true,
						}),
					],
				},
			]),
		),
	);
	for (const event of [RUNTIME, RECOVERIES]) {
		expect(native.listeners.has(`${event}-requested`)).toBe(true);
		expect(native.listeners.has(event)).toBe(false);
	}
	running.end();
	stop();
});

it.each(["?desktop=space", "?popout=space"])(
	"asks the main window for it and holds it in the window %s",
	async (search) => {
		window.history.replaceState(null, "", `/${search}`);
		const stop = startWindowSync();
		await vi.waitFor(() => expect(native.emitTo).toHaveBeenCalledTimes(2));
		for (const event of [RUNTIME, RECOVERIES]) {
			expect(native.emitTo).toHaveBeenCalledWith(
				MAIN_WINDOW,
				`${event}-requested`,
			);
			expect(native.listeners.has(event)).toBe(true);
		}
		expect(native.listeners.get("tauri://destroyed")?.target).toEqual(
			MAIN_WINDOW,
		);

		native.listeners.get(RECOVERIES)?.listener({ payload: [recovery] });
		expect(getHmuxPaneHealth(recovery.paneHealthId)).toMatchObject({
			state: "recovering",
			reason: recovery.reason,
		});
		native.listeners.get(RECOVERIES)?.listener({ payload: [] });
		await vi.waitFor(() =>
			expect(getHmuxPaneHealth(recovery.paneHealthId)).toBeUndefined(),
		);
		stop();
		expect(native.listeners.has(RECOVERIES)).toBe(false);
		expect(native.emitted).toEqual([]);
	},
);
