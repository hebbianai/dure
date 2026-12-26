import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	label: "win-popout-held",
	listen: vi.fn(),
	focus: vi.fn(),
	agent: vi.fn(),
	terminal: vi.fn(),
	browser: vi.fn(),
	mobile: vi.fn(),
	file: vi.fn(),
}));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
	currentWindowLabel: () => mocks.label,
}));
vi.mock("@/lib/platform/tauriBridge", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/tauriBridge")>()),
	listenWhenReady: mocks.listen,
}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/panelFocusHandoff")>()),
	navigateToPanel: mocks.focus,
}));
vi.mock("@/lib/workspace/dock", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock")>()),
	openAgentPanelOnDesktop: mocks.agent,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/terminalOpen")>()),
	openTerminalOnDesktop: mocks.terminal,
}));
vi.mock("@/lib/workspace/dock/openBrowserPanel", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/openBrowserPanel")>()),
	openBrowserPanelOnDesktop: mocks.browser,
}));
vi.mock("@/lib/workspace/dock/openMobileSimulatorPanel", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/openMobileSimulatorPanel")>()),
	openMobileSimulatorPanelOnDesktop: mocks.mobile,
}));
vi.mock("@/lib/files/fileViewerPane", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/files/fileViewerPane")>()),
	restoreHiddenFilePaneOnDesktop: mocks.file,
}));

import {
	type HiddenFilePaneRecord,
	useHiddenFilePanes,
} from "@/lib/workspace/pane/hiddenFilePanesStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import { SPACE_WINDOW_ACTION_EVENT, type SpaceWindowAction } from "./spaceWindow";
import {
	performSpaceWindowAction,
	startSpaceWindowActions,
} from "./spaceWindowActions";

const agent = { id: "agent-1", name: "chat-a" } as Agent;
const record = { desktopId: "held" } as HiddenFilePaneRecord;
const openers = [
	mocks.focus,
	mocks.agent,
	mocks.terminal,
	mocks.browser,
	mocks.mobile,
	mocks.file,
];
const atStart = {
	spaces: useStore.getState().spaces,
	agents: useStore.getState().agents,
	hidden: useHiddenFilePanes.getState().hidden,
};

beforeEach(() => {
	mocks.label = "win-popout-held";
	mocks.listen.mockReset().mockResolvedValue(() => {});
	for (const opener of openers) opener.mockReset();
	useStore.setState({
		spaces: [
			{ id: "home", name: "Home" },
			{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "home" },
			{ id: "other", name: "chat-b", kind: "popout", originSpaceId: "home" },
		],
		agents: [agent],
	});
	useHiddenFilePanes.setState({ hidden: { "file-1": record } });
});

afterEach(() => {
	useStore.setState({ spaces: atStart.spaces, agents: atStart.agents });
	useHiddenFilePanes.setState({ hidden: atStart.hidden });
});

const calls = () => openers.map((opener) => opener.mock.calls);
const only = (opener: (typeof openers)[number], args: unknown[]) =>
	openers.map((one) => (one === opener ? [args] : []));

describe("what another window asks this one to do in its Space", () => {
	const asked: ReadonlyArray<
		readonly [string, SpaceWindowAction, (typeof openers)[number], unknown[]]
	> = [
		[
			"brings a pane forward",
			{ kind: "focus-pane", panelId: "pane-1" },
			mocks.focus,
			["held", "pane-1"],
		],
		[
			"opens an agent's pane",
			{ kind: "open-agent", agentId: "agent-1" },
			mocks.agent,
			["held", agent],
		],
		[
			"opens a terminal",
			{ kind: "open-terminal", terminal: { kind: "local", cwd: "/work/app" } },
			mocks.terminal,
			["held", { kind: "local", cwd: "/work/app" }],
		],
		[
			"opens the browser",
			{ kind: "open-browser", url: "https://example.com/" },
			mocks.browser,
			["held", "https://example.com/"],
		],
		["opens the mobile simulator", { kind: "open-mobile-simulator" }, mocks.mobile, ["held"]],
		[
			"restores a hidden file pane",
			{ kind: "restore-file-pane", panelId: "file-1" },
			mocks.file,
			["held", "file-1", record],
		],
	];

	it.each(asked)("%s, as a click in this window does", (_, action, opener, args) => {
		performSpaceWindowAction("held", action);
		expect(calls()).toEqual(only(opener, args));
	});

	it("restores the very record this window holds, which is what the pane is checked against", () => {
		performSpaceWindowAction("held", { kind: "restore-file-pane", panelId: "file-1" });
		expect(mocks.file.mock.calls[0][2]).toBe(useHiddenFilePanes.getState().hidden["file-1"]);
	});

	it("opens nothing for an agent or a hidden file pane this window does not know", () => {
		performSpaceWindowAction("held", { kind: "open-agent", agentId: "agent-2" });
		performSpaceWindowAction("held", { kind: "restore-file-pane", panelId: "file-2" });
		expect(calls()).toEqual(openers.map(() => []));
	});
});

describe("a window that listens for what it is asked to do", () => {
	const action = { kind: "open-mobile-simulator" } as const;
	async function hear(payload: unknown) {
		await startSpaceWindowActions("held");
		const listener = mocks.listen.mock.calls[0][1] as (event: { payload: unknown }) => void;
		listener({ payload });
	}

	it("hears only what is sent to the window of its Space", async () => {
		const stop = () => {};
		mocks.listen.mockResolvedValue(stop);
		// The label comes from the Space, not from a window bridge that may not be there yet.
		mocks.label = "another-window";
		await expect(startSpaceWindowActions("held")).resolves.toBe(stop);
		expect(mocks.listen).toHaveBeenCalledExactlyOnceWith(
			SPACE_WINDOW_ACTION_EVENT,
			expect.any(Function),
			{ target: { kind: "WebviewWindow", label: "win-popout-held" } },
		);
	});

	it("fails without stopping the page that starts it, for a Space no window can be named after", async () => {
		let started: Promise<unknown> | undefined;
		expect(() => {
			started = startSpaceWindowActions("a b");
		}).not.toThrow();
		await expect(started).rejects.toThrow("invalid popout window label");
		expect(mocks.listen).not.toHaveBeenCalled();
	});

	it("does it for the Space it shows", async () => {
		await hear({ spaceId: "held", action });
		expect(calls()).toEqual(only(mocks.mobile, ["held"]));
	});

	it.each([
		["a Space any window can show", { spaceId: "home", action }],
		["a Space that is in another window", { spaceId: "other", action }],
		["a Space that is gone", { spaceId: "gone", action }],
		["what it cannot read", { spaceId: "held", action: { kind: "close-pane" } }],
		["nothing", undefined],
	])("does nothing for %s", async (_, payload) => {
		await hear(payload);
		expect(calls()).toEqual(openers.map(() => []));
	});
});
