import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	windowLabel: "main",
	openWindows: ["main"],
	emitTo: vi.fn(async () => {}),
	openPopoutWindowQuietly: vi.fn(),
	waitForDesktopDockview: vi.fn(),
	mountedHere: new Set<string>(),
}));

vi.mock("@tauri-apps/api/event", () => ({ emitTo: mocks.emitTo }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: mocks.windowLabel }),
	getAllWebviewWindows: async () =>
		mocks.openWindows.map((label) => ({ label })),
}));
// No other window answers who shows a Space: none does.
vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async () => () => {},
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openPopoutWindowQuietly: mocks.openPopoutWindowQuietly,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/dockRegistry")
	>()),
	getDockview: (spaceId: string) =>
		mocks.mountedHere.has(spaceId) ? {} : undefined,
	waitForDesktopDockview: mocks.waitForDesktopDockview,
}));

import {
	openSpaceOwnWindow,
	routeCliRequestToSpaceOwner,
} from "@/lib/cli/cliSpaceOwnerRouting";
import { popoutWindowLabel } from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";

const home = popoutWindowLabel("held");
const request = (spaceId: string, action = "hmux.create") => ({
	reqId: "request-1",
	action,
	params: { spaceId },
});
const forwarded = () =>
	(mocks.emitTo.mock.calls as unknown[][]).filter(
		(call) => call[1] === "cli:request",
	);
/** Routes a request past the time the other windows have to say who shows
 * its Space: none of them answers here. */
async function routed(spaceId: string, action?: string) {
	vi.useFakeTimers();
	const route = routeCliRequestToSpaceOwner(request(spaceId, action));
	route.catch(() => {});
	await vi.advanceTimersByTimeAsync(500);
	return route;
}

beforeEach(() => {
	mocks.windowLabel = "main";
	mocks.openWindows = ["main"];
	mocks.emitTo.mockReset().mockResolvedValue(undefined);
	mocks.openPopoutWindowQuietly.mockReset().mockResolvedValue(home);
	mocks.waitForDesktopDockview.mockReset().mockResolvedValue(undefined);
	mocks.mountedHere.clear();
	useStore.setState({
		spaces: [
			{ id: "home", name: "Home" },
			{ id: "held", name: "notes", kind: "popout", originSpaceId: "home" },
		],
	});
});

afterEach(() => {
	vi.useRealTimers();
});

describe("a CLI request for a Space whose own window is not open", () => {
	it("has the main window open that window and runs there", async () => {
		await expect(routed("held")).resolves.toEqual({ kind: "elsewhere" });
		// Within the time the app gives a request to be claimed.
		expect(mocks.openPopoutWindowQuietly).toHaveBeenCalledExactlyOnceWith(
			"held",
			3_000,
		);
		expect(forwarded()).toEqual([
			[
				{ kind: "WebviewWindow", label: home },
				"cli:request",
				{
					reqId: "request-1",
					action: "hmux.create",
					params: { spaceId: "held", windowLabel: home },
				},
			],
		]);
		expect(mocks.waitForDesktopDockview).not.toHaveBeenCalled();
	});

	it("has the main window open it also when a pane lookup left the Space mounted there", async () => {
		mocks.mountedHere.add("held");
		await expect(routed("held")).resolves.toEqual({ kind: "elsewhere" });
		expect(mocks.openPopoutWindowQuietly).toHaveBeenCalledExactlyOnceWith(
			"held",
			3_000,
		);
		expect(forwarded()).toHaveLength(1);
		expect(forwarded()[0][0]).toEqual({ kind: "WebviewWindow", label: home });
	});

	it("says that the window is still opening when it does not come in time", async () => {
		mocks.openPopoutWindowQuietly.mockResolvedValue(undefined);
		await expect(routed("held")).rejects.toMatchObject({
			code: "pane_not_found",
			message:
				"Space held is still opening in its own window; run the command again",
		});
		expect(forwarded()).toEqual([]);
	});

	it("is left to the main window by a window that cannot show the Space", async () => {
		mocks.openWindows = ["main", "win-100-1", "win-popout-other"];
		for (const label of ["win-100-1", "win-popout-other"]) {
			mocks.windowLabel = label;
			await expect(routed("held")).resolves.toEqual({ kind: "elsewhere" });
		}
		expect(mocks.openPopoutWindowQuietly).not.toHaveBeenCalled();
		expect(forwarded()).toEqual([]);
	});

	it("opens no window to close a pane there: the saved layout serves that", async () => {
		await expect(routed("held", "pane.close")).resolves.toEqual({
			kind: "local",
			spaceId: "held",
		});
		expect(mocks.openPopoutWindowQuietly).not.toHaveBeenCalled();
		expect(forwarded()).toEqual([]);
		// The main window is not the one that would show the Space.
		expect(mocks.waitForDesktopDockview).not.toHaveBeenCalled();
	});

	it("opens no window for a Space the main window can show, or one that is gone", async () => {
		for (const spaceId of ["home", "gone"]) {
			await expect(routed(spaceId)).resolves.toEqual({
				kind: "local",
				spaceId,
			});
		}
		expect(mocks.openPopoutWindowQuietly).not.toHaveBeenCalled();
		expect(forwarded()).toEqual([]);
		expect(mocks.waitForDesktopDockview).not.toHaveBeenCalled();
	});

	it("leaves a Space without a window of its own to the window that has the request, as before", async () => {
		// The main window does not answer who shows it.
		mocks.openWindows = ["main", "win-popout-other"];
		mocks.windowLabel = "win-popout-other";
		for (const spaceId of ["home", "gone"]) {
			await expect(routed(spaceId)).resolves.toEqual({
				kind: "local",
				spaceId,
			});
		}
		expect(mocks.openPopoutWindowQuietly).not.toHaveBeenCalled();
	});
});

describe("a CLI request that reaches a Space's own window while it loads", () => {
	it("is answered there once that window shows the Space", async () => {
		mocks.windowLabel = home;
		mocks.openWindows = ["main", home];
		let show = () => {};
		mocks.waitForDesktopDockview.mockReturnValue(
			new Promise<void>((resolve) => {
				show = resolve;
			}),
		);
		let answer: unknown = "none yet";
		const routed = routeCliRequestToSpaceOwner({
			...request("held"),
			params: { spaceId: "held", windowLabel: home },
		}).then((route) => {
			answer = route;
		});
		// For as long as the window that opened it waits for it.
		await vi.waitFor(() =>
			expect(mocks.waitForDesktopDockview).toHaveBeenCalledExactlyOnceWith(
				"held",
				3_000,
			),
		);
		await new Promise((resolve) => setTimeout(resolve));
		expect(answer).toBe("none yet");

		show();
		await routed;
		expect(answer).toEqual({ kind: "local", spaceId: "held" });
	});
});

describe("a Space that a request put a pane into", () => {
	it("is shown by the same opener of its own window, which waits three seconds", async () => {
		await expect(openSpaceOwnWindow("held")).resolves.toBe(home);
		expect(mocks.openPopoutWindowQuietly).toHaveBeenCalledExactlyOnceWith(
			"held",
			3_000,
		);
	});
});
