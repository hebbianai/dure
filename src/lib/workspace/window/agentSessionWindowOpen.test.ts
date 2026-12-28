// @vitest-environment jsdom
import {
	afterEach,
	beforeEach,
	describe,
	expect,
	it,
	type MockInstance,
	vi,
} from "vitest";

import type {
	NativeSecondaryWindowOpened,
	NativeSecondaryWindowOptions,
	NativeSecondaryWindowRole,
} from "@/lib/ipc/core";

const mocks = vi.hoisted(() => ({
	constructed: [] as Array<{ label: string; options: Record<string, unknown> }>,
	opened: [] as Array<{
		label: string;
		role: NativeSecondaryWindowRole;
		title: string;
		options?: NativeSecondaryWindowOptions;
		created: boolean;
	}>,
	windowsByLabel: new Map<
		string,
		{
			show: ReturnType<typeof vi.fn>;
			unminimize: ReturnType<typeof vi.fn>;
			setFocus: ReturnType<typeof vi.fn>;
		}
	>(),
	availableMonitors: vi.fn(),
	getByLabel: vi.fn(),
	emitTo: vi.fn(async () => {}),
	setFocus: vi.fn(),
	show: vi.fn(),
	unminimize: vi.fn(),
	windowLabel: "main",
	/** What this window's page reads as its own label; nothing outside the app. */
	thisWindow: undefined as string | undefined,
	webviewStorageOptions: vi.fn(),
	openNativeDesktopWindow: vi.fn(),
	openNativeSecondaryWindow: vi.fn(),
	waitForMountedWorkspaceWindow: vi.fn(),
}));

vi.mock("@/lib/ipc/core", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/core")>()),
	webviewStorageOptions: mocks.webviewStorageOptions,
	openNativeDesktopWindow: mocks.openNativeDesktopWindow,
	openNativeSecondaryWindow: mocks.openNativeSecondaryWindow,
}));
vi.mock("@/lib/ipc", () => ({ setShellGlass: vi.fn() }));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
	currentWindowLabel: () => mocks.thisWindow,
}));
vi.mock("@/lib/workspace/window/mountedWorkspaceWindow", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/mountedWorkspaceWindow")>()),
	waitForMountedWorkspaceWindow: mocks.waitForMountedWorkspaceWindow,
}));
vi.mock("@tauri-apps/api/event", () => ({
	emitTo: mocks.emitTo,
	listen: vi.fn(),
}));
vi.mock("@tauri-apps/api/window", () => ({
	availableMonitors: mocks.availableMonitors,
	getCurrentWindow: () => ({ label: mocks.windowLabel }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	WebviewWindow: class {
		static getByLabel = mocks.getByLabel;
		constructor(label: string, options: Record<string, unknown>) {
			mocks.constructed.push({ label, options });
		}
		setFocus = mocks.setFocus;
		show = mocks.show;
		unminimize = mocks.unminimize;
	},
}));

import {
	closePopoutWindow,
	isMainWindow,
	openAgentDiffWindow,
	openAgentSessionWindow,
	openDesktopWindow,
	openFilePresentationWindow,
	openingSpaceId,
	openPopoutWindow,
	openPopoutWindowQuietly,
	openSourceControlWindow,
	rememberMainDesktopId,
	restoreWindowAfterSecondaryClose,
	startSpaceWindowRequests,
} from "@/lib/workspace/window/windows";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import {
	followedSessionWindowAgent,
	followedSessionWindowLabel,
	followSessionWindow,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { LOADING_WINDOW_WAIT_MS } from "@/lib/workspace/window/mountedWorkspaceWindow";
import {
	requestSpaceWindow,
	SPACE_WINDOW_ACTION_EVENT,
} from "@/lib/workspace/window/spaceWindow";
import { rememberKeepOnTop } from "@/lib/workspace/window/windowKeepOnTop";
import {
	popoutWindowLabel,
	secondaryWindowLabel,
} from "@/lib/workspace/window/windowLabel";
import { currentWindowRole } from "@/lib/workspace/window/windowRole";
import {
	SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
	SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
} from "@/lib/workspace/window/secondaryWindowOperation";
import { useStore } from "@/store";

function createdHandle() {
	return {
		show: mocks.show,
		unminimize: mocks.unminimize,
		setFocus: mocks.setFocus,
	};
}

function recordOpened(
	role: NativeSecondaryWindowRole,
	title: string,
	options?: NativeSecondaryWindowOptions,
): NativeSecondaryWindowOpened {
	const label = secondaryWindowLabel(role);
	const created = !mocks.windowsByLabel.has(label);
	if (created) mocks.windowsByLabel.set(label, createdHandle());
	mocks.opened.push({ label, role, title, options, created });
	return { label, created };
}

beforeEach(() => {
	mocks.constructed.length = 0;
	mocks.opened.length = 0;
	mocks.windowsByLabel.clear();
	mocks.availableMonitors.mockReset().mockResolvedValue([]);
	mocks.getByLabel
		.mockReset()
		.mockImplementation(async (label: string) => mocks.windowsByLabel.get(label) ?? null);
	mocks.emitTo.mockReset().mockResolvedValue(undefined);
	mocks.setFocus.mockReset().mockResolvedValue(undefined);
	mocks.show.mockReset().mockResolvedValue(undefined);
	mocks.unminimize.mockReset().mockResolvedValue(undefined);
	mocks.windowLabel = "main";
	mocks.thisWindow = undefined;
	mocks.webviewStorageOptions.mockReset().mockResolvedValue({});
	mocks.openNativeDesktopWindow.mockReset().mockResolvedValue(undefined);
	mocks.openNativeSecondaryWindow
		.mockReset()
		.mockImplementation(async (role, title, options) =>
			recordOpened(role, title, options),
		);
	mocks.waitForMountedWorkspaceWindow.mockReset().mockResolvedValue({});
	localStorage.clear();
	window.history.replaceState({}, "", "/");
});

afterEach(() => {
	vi.clearAllMocks();
	vi.unstubAllEnvs();
});

describe("native secondary window opening", () => {
	const openers = [
		["popout", () => openPopoutWindow("storage-space", "Space"), { kind: "popout", desktopId: "storage-space" }],
		["diff", () => openAgentDiffWindow("storage-agent", "Agent"), { kind: "diff", agentId: "storage-agent" }],
		[
			"session",
			() => openAgentSessionWindow("storage-agent", "Agent"),
			{ kind: "sessionWindow", agentId: "storage-agent", sourceWindow: "main" },
		],
		["sourceControl", () => openSourceControlWindow(), { kind: "sourceControl" }],
		["presentation", () => openFilePresentationWindow("shot.png"), { kind: "presentation" }],
	] as const;

	it.each(openers)("opens %s atomically through the native command without JS WebviewWindow lookup, creation, reveal or storage IPC", async (_, open, expectedRole) => {
		await open();
		expect(mocks.constructed).toHaveLength(0);
		expect(mocks.webviewStorageOptions).not.toHaveBeenCalled();
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.unminimize).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ role: expectedRole, created: true });
	});

	it.each(openers.slice(0, 4))("logs a native refusal for %s without revealing", async (_, open) => {
		mocks.openNativeSecondaryWindow.mockRejectedValue(new Error("pane_window_required"));
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		try {
			await open();
			expect(mocks.constructed).toHaveLength(0);
			expect(mocks.show).not.toHaveBeenCalled();
			expect(log).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({
				message: "pane_window_required",
			}));
		} finally {
			log.mockRestore();
		}
	});

	it("reports a cross-window reuse when the presentation window already existed in Rust", async () => {
		mocks.windowsByLabel.set("win-presentation", createdHandle());
		await expect(openFilePresentationWindow("shot.png")).resolves.toBe("revealed");
		expect(mocks.opened).toEqual([
			{
				label: "win-presentation",
				role: { kind: "presentation" },
				title: "shot.png",
				options: { focus: true, alwaysOnTop: false },
				created: false,
			},
		]);
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
	});

	it("reveals an existing window atomically through the native opener without JS lookup or reveal", async () => {
		mocks.windowsByLabel.set("win-popout-existing-storage", createdHandle());
		await openPopoutWindow("existing-storage");
		expect(mocks.opened).toEqual([
			{
				label: "win-popout-existing-storage",
				role: { kind: "popout", desktopId: "existing-storage" },
				title: "Dure",
				options: { focus: true, alwaysOnTop: false },
				created: false,
			},
		]);
		expect(mocks.constructed).toHaveLength(0);
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
	});
});

describe("full workspace window", () => {
	it("is opened by the native app, which chooses its label, page and storage", async () => {
		const spaces = useStore.getState().spaces;
		useStore.setState({
			spaces: [...spaces, { ...spaces[0], id: "desk-torn", name: "Torn" }],
		});
		try {
			await openDesktopWindow("desk-torn");
			expect(mocks.openNativeDesktopWindow).toHaveBeenCalledExactlyOnceWith(
				"desk-torn",
				"Dure — Torn",
			);
			expect(mocks.constructed).toHaveLength(0);
			expect(mocks.webviewStorageOptions).not.toHaveBeenCalled();
		} finally {
			useStore.setState({ spaces });
		}
	});

	it("logs a refusal instead of throwing", async () => {
		const refusal = "full_window_required";
		mocks.openNativeDesktopWindow.mockRejectedValue(refusal);
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		try {
			await openDesktopWindow("desk-unknown");
			expect(mocks.openNativeDesktopWindow).toHaveBeenCalledWith(
				"desk-unknown",
				"Dure",
			);
			expect(log).toHaveBeenCalledWith(expect.any(String), refusal);
		} finally {
			log.mockRestore();
		}
	});
});

describe("popout creation acknowledgement", () => {
	it("stays pending until native open-or-reveal completes", async () => {
		let resolveOpen: ((value: NativeSecondaryWindowOpened) => void) | undefined;
		mocks.openNativeSecondaryWindow.mockImplementationOnce(
			(role, title, options) =>
				new Promise<NativeSecondaryWindowOpened>((resolve) => {
					resolveOpen = (value) => resolve(value);
					void { role, title, options };
				}),
		);
		let settled = false;
		const pending = openPopoutWindow("pending-popout").then((result) => { settled = true; return result; });
		try {
			await vi.waitFor(() => expect(mocks.openNativeSecondaryWindow).toHaveBeenCalledOnce());
			expect(settled).toBe(false);
			resolveOpen?.(recordOpened({ kind: "popout", desktopId: "pending-popout" }, "Dure", { focus: true, alwaysOnTop: false }));
			expect(await pending).toBe(true);
			expect(mocks.show).not.toHaveBeenCalled();
		} finally {
			resolveOpen?.({ label: "win-popout-pending-popout", created: true });
			await pending;
		}
	});
	it("reports native creation failure to the pane move caller", async () => {
		mocks.openNativeSecondaryWindow.mockRejectedValueOnce("native creation failed");
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		try { expect(await openPopoutWindow("failed-popout")).toBe(false); }
		finally { log.mockRestore(); }
		expect(mocks.show).not.toHaveBeenCalled();
	});
	it("reveals an existing popout atomically through Rust before reporting success", async () => {
		mocks.windowsByLabel.set("win-popout-existing-popout", createdHandle());
		expect(await openPopoutWindow("existing-popout")).toBe(true);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label: "win-popout-existing-popout",
			created: false,
			options: { focus: true, alwaysOnTop: false },
		});
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
	});
});

describe("an opening on a busy machine", () => {
	let log: MockInstance;
	beforeEach(() => {
		log = vi.spyOn(console, "error").mockImplementation(() => {});
	});
	afterEach(() => {
		log.mockRestore();
		vi.useRealTimers();
	});

	it("opens a popout window when native creation takes seconds", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 4_000),
			),
		);
		const opened = openPopoutWindow("late-popout");
		await vi.advanceTimersByTimeAsync(4_200);

		expect(await opened).toBe(true);
		expect(log).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: true, options: { focus: true } });
	});

	it("brings forward a popout window that is there, as slowly", async () => {
		vi.useFakeTimers();
		mocks.windowsByLabel.set("win-popout-busy-existing-popout", createdHandle());
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 4_000),
			),
		);
		const opened = openPopoutWindow("busy-existing-popout");
		await vi.advanceTimersByTimeAsync(4_200);

		expect(await opened).toBe(true);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: false, options: { focus: true } });
	});

	it("opens a large window when native creation takes seconds", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 4_000),
			),
		);
		const opened = openAgentSessionWindow("late-agent");
		await vi.advanceTimersByTimeAsync(4_200);
		await opened;

		expect(log).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: true, options: { focus: true } });
	});

	it("brings forward a large window that is there, as slowly", async () => {
		vi.useFakeTimers();
		mocks.windowsByLabel.set("win-session-busy-existing-agent", createdHandle());
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 4_000),
			),
		);
		const opened = openAgentSessionWindow("busy-existing-agent");
		await vi.advanceTimersByTimeAsync(4_200);
		await opened;

		expect(log).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: false, options: { focus: true } });
	});

	it("gives up an opening that got no answer in ten seconds, and not before", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce(() => new Promise(() => {}));
		let opened: boolean | undefined;
		void openPopoutWindow("silent-popout").then((value) => {
			opened = value;
		});
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_OPEN_TIMEOUT_MS - 100);
		expect(opened).toBeUndefined();
		await vi.advanceTimersByTimeAsync(200);

		expect(opened).toBe(false);
		expect(mocks.openNativeSecondaryWindow).toHaveBeenCalledOnce();
		expect(mocks.opened).toHaveLength(0);
	});
});

describe("a popout window and the keyboard", () => {
	it("takes the keyboard when a person opens it", async () => {
		expect(await openPopoutWindow("asked-popout", "chat-a")).toBe(true);
		expect(mocks.opened[0].options).toMatchObject({ focus: true });
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
	});
	it("leaves the keyboard where it is when it comes back by itself", async () => {
		expect(
			await openPopoutWindow("restored-popout", "chat-a", { focus: false }),
		).toBe(true);
		expect(mocks.opened[0].options).toMatchObject({ focus: false });
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
	});
	it("leaves one that is there as it is when it is not to take the keyboard", async () => {
		mocks.windowsByLabel.set("win-popout-existing-popout", createdHandle());
		expect(
			await openPopoutWindow("existing-popout", "chat-a", { focus: false }),
		).toBe(true);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			created: false,
			options: { focus: false },
		});
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
	});
});

describe("a popout window's size and place", () => {
	const display = {
		scaleFactor: 1,
		workArea: { position: { x: 0, y: 0 }, size: { width: 1920, height: 1080 } },
	};
	/** A frame as an earlier run of the app left it for this Space's window. */
	const leftAt = (
		spaceId: string,
		frame: { x: number; y: number; width: number; height: number; maximized?: boolean },
	) =>
		localStorage.setItem(
			"dure-window-frames",
			JSON.stringify({ [popoutWindowLabel(spaceId)]: frame }),
		);

	it("opens at the default size, where the system puts it, when none were saved", async () => {
		expect(await openPopoutWindow("new-popout", "chat-a")).toBe(true);

		const { options } = mocks.opened[0];
		expect(options?.frame).toBeUndefined();
		expect(mocks.availableMonitors).not.toHaveBeenCalled();
	});

	it("comes back where it was left, at the size it had, maximized if it was", async () => {
		const left = { x: 300, y: 200, width: 900, height: 600, maximized: true };
		leftAt("left-popout", left);
		mocks.availableMonitors.mockResolvedValue([display]);

		expect(
			await openPopoutWindow("left-popout", "chat-a", { focus: false }),
		).toBe(true);

		expect(mocks.opened[0].options?.frame).toEqual(left);
	});

	it("keeps its size and lets the system place it when no display shows that place", async () => {
		leftAt("far-popout", { x: 2900, y: 200, width: 900, height: 600 });
		mocks.availableMonitors.mockResolvedValue([display]);

		expect(await openPopoutWindow("far-popout", "chat-a")).toBe(true);

		const frame = mocks.opened[0].options?.frame;
		expect(frame).toEqual({ width: 900, height: 600 });
	});

	it("reuses an existing popout atomically without creating a second window", async () => {
		leftAt("existing-popout", { x: 300, y: 200, width: 900, height: 600 });
		mocks.windowsByLabel.set("win-popout-existing-popout", createdHandle());

		expect(await openPopoutWindow("existing-popout", "chat-a")).toBe(true);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label: "win-popout-existing-popout",
			created: false,
			options: { focus: true },
		});
	});

	it("still opens a popout if reading displays for a saved frame stalls", async () => {
		vi.useFakeTimers();
		try {
			leftAt("stalled-monitors-popout", { x: 300, y: 200, width: 900, height: 600 });
			mocks.availableMonitors.mockImplementation(() => new Promise(() => {}));

			const opened = openPopoutWindow("stalled-monitors-popout", "chat-a");
			await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS + 50);

			expect(await opened).toBe(true);
			expect(mocks.opened).toHaveLength(1);
			expect(mocks.opened[0]).toMatchObject({
				label: "win-popout-stalled-monitors-popout",
				created: true,
				options: { focus: true, alwaysOnTop: false },
			});
			expect(mocks.opened[0].options?.frame).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});
});

describe("a popout Space a person goes to from another window", () => {
	let stop = () => {};
	let spaces = useStore.getState().spaces;

	beforeEach(() => {
		spaces = useStore.getState().spaces;
		useStore.setState({
			spaces: [
				{ id: "home", name: "Home" },
				{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "home" },
			],
		});
		stop = startSpaceWindowRequests();
	});
	afterEach(() => {
		stop();
		useStore.setState({ spaces });
	});

	it("opens its window, which takes the keyboard", async () => {
		requestSpaceWindow("held");
		await vi.waitFor(() => expect(mocks.opened).toHaveLength(1));
		expect(mocks.opened[0]).toMatchObject({
			label: popoutWindowLabel("held"),
			title: "chat-a",
			options: { focus: true },
			created: true,
		});
	});

	it("brings its window forward when it is there", async () => {
		mocks.windowsByLabel.set(popoutWindowLabel("held"), createdHandle());
		requestSpaceWindow("held");
		await vi.waitFor(() => expect(mocks.opened).toHaveLength(1));
		expect(mocks.opened[0]).toMatchObject({
			label: popoutWindowLabel("held"),
			options: { focus: true },
			created: false,
		});
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
	});

	it("opens nothing for a Space without a window of its own, or once stopped", async () => {
		requestSpaceWindow("home", { kind: "open-mobile-simulator" });
		requestSpaceWindow("gone");
		stop();
		requestSpaceWindow("held");
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(0);
		expect(mocks.emitTo).not.toHaveBeenCalled();
	});

	const action = { kind: "focus-pane", panelId: "pane-1" } as const;
	const sent = () =>
		(mocks.emitTo.mock.calls as unknown[][]).filter(
			(call) => call[1] === SPACE_WINDOW_ACTION_EVENT,
		);

	it("tells its window what to do there, once that window shows the Space", async () => {
		mocks.windowsByLabel.set(popoutWindowLabel("held"), createdHandle());
		let shown = () => {};
		mocks.waitForMountedWorkspaceWindow.mockReturnValue(
			new Promise<void>((resolve) => {
				shown = resolve;
			}),
		);

		requestSpaceWindow("held", action);
		// A window that is still loading its page would hear nothing.
		await vi.waitFor(() =>
			expect(mocks.waitForMountedWorkspaceWindow).toHaveBeenCalledExactlyOnceWith(
				"held",
				popoutWindowLabel("held"),
				LOADING_WINDOW_WAIT_MS,
			),
		);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: false, options: { focus: true } });
		expect(sent()).toEqual([]);

		shown();
		await vi.waitFor(() =>
			expect(sent()).toEqual([
				[
					{ kind: "WebviewWindow", label: popoutWindowLabel("held") },
					SPACE_WINDOW_ACTION_EVENT,
					{ spaceId: "held", action },
				],
			]),
		);
	});

	it("waits for a window that is already being opened, brings it forward and tells it", async () => {
		let created = () => {};
		mocks.openNativeSecondaryWindow.mockImplementationOnce(
			(role, title, options) =>
				new Promise<NativeSecondaryWindowOpened>((resolve) => {
					created = () => resolve(recordOpened(role, title, options));
				}),
		);
		// As the app brings the window back when it starts: without the keyboard.
		void openPopoutWindow("held", "chat-a", { focus: false });
		await vi.waitFor(() => expect(mocks.openNativeSecondaryWindow).toHaveBeenCalledOnce());

		// That opening is still under way: this one opens no second window.
		requestSpaceWindow("held", action);
		await new Promise((resolve) => setTimeout(resolve, 120));
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();
		expect(sent()).toEqual([]);

		created();
		await vi.waitFor(() => expect(mocks.setFocus).toHaveBeenCalledOnce());
		await vi.waitFor(() =>
			expect(sent()).toEqual([
				[
					{ kind: "WebviewWindow", label: popoutWindowLabel("held") },
					SPACE_WINDOW_ACTION_EVENT,
					{ spaceId: "held", action },
				],
			]),
		);
		expect(mocks.opened).toHaveLength(1);
	});

	it("brings a window that is being opened forward when showing it takes seconds", async () => {
		vi.useFakeTimers();
		try {
			let created = () => {};
			mocks.openNativeSecondaryWindow.mockImplementationOnce(
				(role, title, options) =>
					new Promise<NativeSecondaryWindowOpened>((resolve) => {
						created = () => resolve(recordOpened(role, title, options));
					}),
			);
			void openPopoutWindow("held", "chat-a", { focus: false });
			await vi.waitFor(() => expect(mocks.openNativeSecondaryWindow).toHaveBeenCalledOnce());
			requestSpaceWindow("held", action);
			await vi.advanceTimersByTimeAsync(100);

			mocks.show.mockImplementation(
				() => new Promise((resolve) => setTimeout(resolve, 3_000)),
			);
			created();
			await vi.advanceTimersByTimeAsync(3_500);

			expect(mocks.setFocus).toHaveBeenCalledOnce();
			expect(sent()).toHaveLength(1);
		} finally {
			vi.useRealTimers();
		}
	});

	it("tells its window nothing more when a person only goes there", async () => {
		mocks.windowsByLabel.set(popoutWindowLabel("held"), createdHandle());
		requestSpaceWindow("held");
		await vi.waitFor(() => expect(mocks.opened).toHaveLength(1));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();
		expect(sent()).toEqual([]);
	});

	it("tells its window nothing when that window never shows the Space", async () => {
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		const never = new Error("A destination window has not reported its mounted workspace.");
		mocks.waitForMountedWorkspaceWindow.mockRejectedValue(never);
		try {
			requestSpaceWindow("held", action);
			await vi.waitFor(() => expect(log).toHaveBeenCalledWith(expect.any(String), never));
			expect(sent()).toEqual([]);
		} finally {
			log.mockRestore();
		}
	});
});

describe("a popout Space's window opened for what a person did not go to", () => {
	const label = popoutWindowLabel("held");
	const existing = { show: mocks.show, unminimize: mocks.unminimize, setFocus: mocks.setFocus };
	let spaces = useStore.getState().spaces;

	beforeEach(() => {
		spaces = useStore.getState().spaces;
		useStore.setState({
			spaces: [
				{ id: "home", name: "Home" },
				{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "home" },
			],
		});
	});
	afterEach(() => {
		vi.useRealTimers();
		useStore.setState({ spaces });
	});

	it("opens without the keyboard and answers its label once it shows the Space", async () => {
		let shown = () => {};
		mocks.waitForMountedWorkspaceWindow.mockReturnValue(
			new Promise<void>((resolve) => {
				shown = resolve;
			}),
		);
		let answer: string | undefined = "none yet";
		const opened = openPopoutWindowQuietly("held", 3_000).then((value) => {
			answer = value;
		});
		await vi.waitFor(() =>
			expect(mocks.waitForMountedWorkspaceWindow).toHaveBeenCalledOnce(),
		);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label,
			title: "chat-a",
			options: { focus: false },
		});
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
		const [spaceId, windowLabel, wait] =
			mocks.waitForMountedWorkspaceWindow.mock.calls[0];
		expect([spaceId, windowLabel]).toEqual(["held", label]);
		expect(wait).toBeGreaterThan(2_000);
		expect(wait).toBeLessThanOrEqual(3_000);
		// A window that is still loading its page would hear nothing.
		expect(answer).toBe("none yet");

		shown();
		await opened;
		expect(answer).toBe(label);
	});

	it("leaves a window that is there as it is", async () => {
		mocks.windowsByLabel.set(label, createdHandle());
		await expect(openPopoutWindowQuietly("held", 3_000)).resolves.toBe(label);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label,
			created: false,
			options: { focus: false },
		});
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
	});

	it("waits for the window that an opening already under way brings", async () => {
		vi.useFakeTimers();
		// A person's opening of it holds the label; its window comes later.
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 1_000),
			),
		);
		const first = openPopoutWindow("held", "chat-a");
		await vi.advanceTimersByTimeAsync(0);
		let there = false;
		mocks.getByLabel.mockImplementation(async () => (there ? existing : null));
		const second = openPopoutWindowQuietly("held", 3_000);
		await vi.advanceTimersByTimeAsync(500);
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();

		there = true;
		await vi.advanceTimersByTimeAsync(1_000);
		await expect(second).resolves.toBe(label);
		await first;
		// One window: the second opening made none.
		expect(mocks.opened.length).toBeLessThanOrEqual(1);
		const wait = mocks.waitForMountedWorkspaceWindow.mock.calls[0][2];
		expect(wait).toBeGreaterThan(0);
		expect(wait).toBeLessThan(3_000);
	});

	it("answers nothing when an opening under way brings no window in time", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 5_000),
			),
		);
		const first = openPopoutWindow("held", "chat-a");
		await vi.advanceTimersByTimeAsync(0);
		const second = openPopoutWindowQuietly("held", 3_000);
		await vi.advanceTimersByTimeAsync(3_100);

		await expect(second).resolves.toBeUndefined();
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();
		await vi.advanceTimersByTimeAsync(5_000);
		await first;
	});

	it("opens nothing for a Space without a window of its own", async () => {
		await expect(openPopoutWindowQuietly("home", 3_000)).resolves.toBeUndefined();
		await expect(openPopoutWindowQuietly("gone", 3_000)).resolves.toBeUndefined();
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.opened).toHaveLength(0);
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();
	});

	it("answers nothing when the window does not show the Space, and logs why", async () => {
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		const reason = new Error("not mounted");
		mocks.waitForMountedWorkspaceWindow.mockRejectedValue(reason);
		await expect(openPopoutWindowQuietly("held", 3_000)).resolves.toBeUndefined();
		expect(mocks.opened).toHaveLength(1);
		expect(log).toHaveBeenCalledExactlyOnceWith(
			"[popout window:held] not ready for a request",
			reason,
		);
		log.mockRestore();
	});

	it("gives the showing what the opening left of the wait", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 2_000),
			),
		);
		const opened = openPopoutWindowQuietly("held", 3_000);
		await vi.advanceTimersByTimeAsync(2_100);

		await expect(opened).resolves.toBe(label);
		const wait = mocks.waitForMountedWorkspaceWindow.mock.calls[0][2];
		expect(wait).toBeGreaterThan(0);
		expect(wait).toBeLessThanOrEqual(1_000);
	});

	it("answers nothing when the opening takes longer than the wait", async () => {
		vi.useFakeTimers();
		mocks.openNativeSecondaryWindow.mockImplementationOnce((role, title, options) =>
			new Promise((resolve) =>
				setTimeout(() => resolve(recordOpened(role, title, options)), 4_000),
			),
		);
		const opened = openPopoutWindowQuietly("held", 3_000);
		await vi.advanceTimersByTimeAsync(3_000);

		await expect(opened).resolves.toBeUndefined();
		expect(mocks.waitForMountedWorkspaceWindow).not.toHaveBeenCalled();
		// The window goes on opening.
		await vi.advanceTimersByTimeAsync(2_000);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0].options).toMatchObject({ focus: false });
	});
});

describe("the Space a window opens on", () => {
	const spaces = [
		{ id: "one" },
		{ id: "two" },
		{ id: "held", kind: "popout" as const },
	];
	beforeEach(() => {
		mocks.thisWindow = "main";
	});

	it("is the one the main window last showed", () => {
		rememberMainDesktopId("two");
		expect(openingSpaceId(spaces)).toBe("two");
	});

	it("is the first one when the last one shown is gone, or there was none", () => {
		expect(openingSpaceId(spaces)).toBe("one");
		rememberMainDesktopId("gone");
		expect(openingSpaceId(spaces)).toBe("one");
		expect(openingSpaceId([])).toBeUndefined();
	});

	it("is never a popout Space, which its own window shows", () => {
		rememberMainDesktopId("held");
		expect(openingSpaceId(spaces)).toBe("one");
		expect(openingSpaceId([spaces[2], spaces[1]])).toBe("two");
	});

	it("is the one a full window's address names", () => {
		mocks.thisWindow = "win-1751234567890-0";
		window.history.replaceState({}, "", "/?desktop=two");
		rememberMainDesktopId("one");
		expect(openingSpaceId(spaces)).toBe("two");
	});
});

describe("popout window close after a failed move", () => {
	afterEach(() => vi.useRealTimers());

	it("closes the window of the Space", async () => {
		const close = vi.fn(async () => {});
		mocks.getByLabel.mockImplementation(async (label: string) =>
			label === popoutWindowLabel("gone-space") ? { close } : null,
		);
		await closePopoutWindow("gone-space");
		expect(close).toHaveBeenCalledOnce();
	});

	it("closes a window that appears after its creation was given up on", async () => {
		vi.useFakeTimers();
		const close = vi.fn(async () => {});
		const closing = closePopoutWindow("late-space");
		await vi.advanceTimersByTimeAsync(3_000);
		expect(close).not.toHaveBeenCalled();
		mocks.getByLabel.mockResolvedValue({ close });
		await vi.advanceTimersByTimeAsync(600);
		await closing;
		expect(close).toHaveBeenCalledOnce();
	});

	it("keeps looking after a lookup fails", async () => {
		vi.useFakeTimers();
		const close = vi.fn(async () => {});
		mocks.getByLabel
			.mockRejectedValueOnce(new Error("lookup failed"))
			.mockResolvedValue({ close });
		const closing = closePopoutWindow("busy-space");
		await vi.advanceTimersByTimeAsync(600);
		await closing;
		expect(close).toHaveBeenCalledOnce();
	});

	it("stops looking for a window that never appears", async () => {
		vi.useFakeTimers();
		const closing = closePopoutWindow("no-space");
		await vi.advanceTimersByTimeAsync(10_600);
		await expect(closing).resolves.toBeUndefined();
		expect(mocks.getByLabel.mock.calls.length).toBeLessThan(30);
		expect(vi.getTimerCount()).toBe(0);
	});
});

describe("agent session secondary window", () => {
	it("classifies the URL as a secondary window", () => {
		window.history.replaceState({}, "", "/?sessionWindow=agent-1");
		expect(currentWindowRole()).toEqual({
			kind: "sessionWindow",
			agentId: "agent-1",
			source: { windowLabel: "main" },
		});
		expect(isMainWindow()).toBe(false);
	});

	it("opens a stable large window atomically without serializing runtime state", async () => {
		await openAgentSessionWindow("agent-1", "UI polish");

		expect(mocks.opened).toEqual([
			{
				label: "win-session-agent-1",
				role: {
					kind: "sessionWindow",
					agentId: "agent-1",
					sourceWindow: "main",
				},
				title: "Dure — UI polish",
				options: { focus: true, alwaysOnTop: false },
				created: true,
			},
		]);
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.unminimize).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
	});

	it("opens a large window kept on top at that level, and others at the normal one", async () => {
		await rememberKeepOnTop(localStorage, "win-session-agent-1", true);

		await openAgentSessionWindow("agent-1", "UI polish");
		await openAgentSessionWindow("agent-2", "Docs");
		await openAgentDiffWindow("agent-1");

		expect(
			mocks.opened.map(({ label, options }) => [label, options?.alwaysOnTop]),
		).toEqual([
			["win-session-agent-1", true],
			["win-session-agent-2", false],
			["win-diff-agent-1", false],
		]);
	});

	it("records a non-main workspace as the return target", async () => {
		mocks.windowLabel = "win-workspace-2";

		await openAgentSessionWindow(
			"agent-2",
			undefined,
			"desktop-2:agent:agent-2",
		);

		expect(mocks.opened[0]?.role).toEqual({
			kind: "sessionWindow",
			agentId: "agent-2",
			sourceWindow: "win-workspace-2",
			sourcePane: "desktop-2:agent:agent-2",
		});
		window.history.replaceState(
			{},
			"",
			"/?sessionWindow=agent-2&sourceWindow=win-workspace-2&sourcePane=desktop-2%3Aagent%3Aagent-2",
		);
		expect(currentWindowRole()).toMatchObject({
			kind: "sessionWindow",
			source: {
				windowLabel: "win-workspace-2",
				paneOwnerId: "desktop-2:agent:agent-2",
			},
		});
	});

	it("opens and reveals it from the Work view without moving the main window", async () => {
		useStore.setState({ activeSpaceId: "desktop-1" });
		useWindowSidebarStore.getState().setTab("work");
		useWorkConversationStore.getState().select("local\nagent-1");
		const place = () => ({
			tab: useWindowSidebarStore.getState().tab,
			activeSpaceId: useStore.getState().activeSpaceId,
			selected: useWorkConversationStore.getState().selected,
		});
		try {
			await openAgentSessionWindow(
				"agent-1",
				"UI polish",
				"desktop-2:agent:agent-1",
			);
			expect(mocks.opened).toHaveLength(1);
			await openAgentSessionWindow(
				"agent-1",
				"UI polish",
				"desktop-2:agent:agent-1",
			);

			expect(place()).toEqual({
				tab: "work",
				activeSpaceId: "desktop-1",
				selected: "local\nagent-1",
			});
		} finally {
			useWindowSidebarStore.getState().setTab("spaces");
		}
	});

	describe("a large window that followed a conversation to another Agent", () => {
		const nativeWindow = () => ({
			show: vi.fn(async () => {}),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
		});

		it("comes forward for the Agent it shows now", async () => {
			const following = nativeWindow();
			mocks.getByLabel.mockImplementation(async (label) =>
				label === "win-session-agent-1" ? following : null,
			);
			followSessionWindow("win-session-agent-1", "agent-2");

			await openAgentSessionWindow("agent-2", "UI polish", "desktop-1:pane-1");

			expect(mocks.opened).toEqual([]);
			expect(following.setFocus).toHaveBeenCalledOnce();
			expect(mocks.emitTo).toHaveBeenCalledWith(
				{ kind: "WebviewWindow", label: "win-session-agent-1" },
				"dure://agent-session/source-window-changed",
				expect.objectContaining({ agentId: "agent-2" }),
			);
		});

		it("comes forward as slowly as the look for it is answered", async () => {
			vi.useFakeTimers();
			try {
				const following = nativeWindow();
				mocks.getByLabel.mockImplementation(
					(label) =>
						new Promise((resolve) =>
							setTimeout(
								() =>
									resolve(label === "win-session-agent-1" ? following : null),
								3_000,
							),
						),
				);
				followSessionWindow("win-session-agent-1", "agent-2");
				const opened = openAgentSessionWindow("agent-2", "UI polish");
				await vi.advanceTimersByTimeAsync(3_100);
				await opened;

				expect(mocks.opened).toEqual([]);
				expect(following.setFocus).toHaveBeenCalledOnce();
			} finally {
				vi.useRealTimers();
			}
		});

		it("is forgotten when it is gone before a new window under the old label is built", async () => {
			followSessionWindow("win-session-agent-1", "agent-2");
			await openAgentSessionWindow("agent-2", "UI polish");
			expect(mocks.opened.map(({ label }) => label)).toEqual([
				"win-session-agent-2",
			]);
			expect(followedSessionWindowLabel("agent-2")).toBeUndefined();

			// Re-seed a stale followed record for a closed win-session-agent-1:
			// it must be cleared BEFORE Rust builds the fresh window so the
			// mounting page does not read the stale target.
			followSessionWindow("win-session-agent-1", "agent-3");
			let observedDuringOpen: string | undefined = "not-checked";
			mocks.openNativeSecondaryWindow.mockImplementationOnce(
				async (role, title, options) => {
					observedDuringOpen = followedSessionWindowAgent("win-session-agent-1");
					return recordOpened(role, title, options);
				},
			);
			await openAgentSessionWindow("agent-1", "Docs");
			expect(observedDuringOpen).toBeUndefined();
			expect(followedSessionWindowLabel("agent-3")).toBeUndefined();
		});
	});

	it("focuses an existing Agent window atomically without creating another observer", async () => {
		mocks.windowLabel = "win-workspace-3";
		mocks.windowsByLabel.set("win-session-agent-1", createdHandle());

		await openAgentSessionWindow(
			"agent-1",
			undefined,
			"desktop-3:agent:agent-1",
		);

		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label: "win-session-agent-1",
			created: false,
			options: { focus: true, alwaysOnTop: false },
		});
		expect(mocks.getByLabel).not.toHaveBeenCalled();
		expect(mocks.show).not.toHaveBeenCalled();
		expect(mocks.unminimize).not.toHaveBeenCalled();
		expect(mocks.setFocus).not.toHaveBeenCalled();
		expect(mocks.emitTo).toHaveBeenCalledWith(
			{ kind: "WebviewWindow", label: "win-session-agent-1" },
			"dure://agent-session/source-window-changed",
			{
				agentId: "agent-1",
				sourceWindowLabel: "win-workspace-3",
				sourcePaneOwnerId: "desktop-3:agent:agent-1",
			},
		);
	});

	it("reveals an existing window without waiting for source-event delivery", async () => {
		mocks.windowsByLabel.set("win-session-agent-1", createdHandle());
		mocks.emitTo.mockImplementation(() => new Promise(() => {}));

		await openAgentSessionWindow(
			"agent-1",
			undefined,
			"desktop-3:agent:agent-1",
		);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({ created: false, options: { focus: true } });
		expect(mocks.emitTo).toHaveBeenCalledOnce();
	});

	it("restores and focuses the exact non-main source window", async () => {
		const source = {
			show: vi.fn(async () => {}),
			unminimize: vi.fn(async () => {}),
			setFocus: vi.fn(async () => {}),
		};
		mocks.getByLabel.mockResolvedValue(source);

		await restoreWindowAfterSecondaryClose("win-workspace-2");

		expect(mocks.getByLabel).toHaveBeenCalledWith("win-workspace-2");
		expect(source.show).toHaveBeenCalledOnce();
		expect(source.unminimize).toHaveBeenCalledOnce();
		expect(source.setFocus).toHaveBeenCalledOnce();
	});

	it("reuses a late-appearing window atomically through Rust after a stalled opening", async () => {
		vi.useFakeTimers();
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		mocks.openNativeSecondaryWindow.mockImplementationOnce(() => new Promise(() => {}));
		const stalled = openAgentSessionWindow("agent-1");
		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_OPEN_TIMEOUT_MS + 50);
		await stalled;

		// The first opening completed late in Rust: the next call atomically
		// reveals the existing window instead of creating a duplicate.
		mocks.windowsByLabel.set("win-session-agent-1", createdHandle());
		await openAgentSessionWindow("agent-1", undefined, "desktop-1:agent:agent-1");

		expect(mocks.openNativeSecondaryWindow).toHaveBeenCalledTimes(2);
		expect(mocks.opened).toHaveLength(1);
		expect(mocks.opened[0]).toMatchObject({
			label: "win-session-agent-1",
			created: false,
			options: { focus: true },
		});
		expect(mocks.emitTo).toHaveBeenCalledWith(
			{ kind: "WebviewWindow", label: "win-session-agent-1" },
			"dure://agent-session/source-window-changed",
			expect.objectContaining({ agentId: "agent-1" }),
		);
		error.mockRestore();
		vi.useRealTimers();
	});

	it("does not create when a followed-window lookup times out", async () => {
		vi.useFakeTimers();
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		followSessionWindow("win-session-agent-1", "agent-lookup-timeout");
		mocks.getByLabel.mockImplementation(() => new Promise(() => {}));
		const pending = openAgentSessionWindow("agent-lookup-timeout");

		await vi.advanceTimersByTimeAsync(SECONDARY_WINDOW_OPEN_TIMEOUT_MS);
		await pending;

		expect(mocks.openNativeSecondaryWindow).not.toHaveBeenCalled();
		error.mockRestore();
		vi.useRealTimers();
	});
});
