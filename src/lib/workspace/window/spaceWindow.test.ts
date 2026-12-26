import { afterEach, describe, expect, it, vi } from "vitest";

const current = vi.hoisted(() => ({ label: undefined as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", () => ({
	currentWindowLabel: () => current.label,
}));

import {
	onSpaceWindowRequest,
	parseSpaceWindowActionRequest,
	requestSpaceWindow,
	type SpaceWindowAction,
	type SpaceWindowRequest,
	thisWindowShows,
} from "./spaceWindow";
import { popoutWindowLabel } from "./windowLabel";

const regular = { id: "home" };
const popout = { id: "held", kind: "popout" as const };
const otherWindows = [
	["the main window", "main"],
	["a full window", "win-1751234567890-0"],
	["another popout window", popoutWindowLabel("other")],
	["a session window", "win-session-agent-1"],
] as const;

afterEach(() => {
	current.label = undefined;
});

describe("the Spaces this window shows", () => {
	it.each(otherWindows)("leaves a popout Space to its own window in %s", (_, label) => {
		current.label = label;
		expect(thisWindowShows(popout)).toBe(false);
	});

	it("shows a popout Space in its own window", () => {
		current.label = popoutWindowLabel(popout.id);
		expect(thisWindowShows(popout)).toBe(true);
	});

	it.each(otherWindows)("does not judge a regular Space in %s", (_, label) => {
		current.label = label;
		expect(thisWindowShows(regular)).toBe(true);
	});

	it("shows any Space where there is no window to tell apart", () => {
		expect(thisWindowShows(popout)).toBe(true);
	});

	it("shows a popout Space whose ID can name no window", () => {
		current.label = "main";
		expect(thisWindowShows({ id: "no window/label", kind: "popout" })).toBe(true);
	});
});

describe("a request for a Space's window", () => {
	it("reaches each listener until it stops", () => {
		const first: SpaceWindowRequest[] = [];
		const second: SpaceWindowRequest[] = [];
		const stopFirst = onSpaceWindowRequest((request) => first.push(request));
		const stopSecond = onSpaceWindowRequest((request) => second.push(request));
		requestSpaceWindow("held");
		stopFirst();
		requestSpaceWindow("other");
		stopSecond();
		expect(first).toEqual([{ spaceId: "held" }]);
		expect(second).toEqual([{ spaceId: "held" }, { spaceId: "other" }]);
	});

	it("carries what the window is to do there", () => {
		const heard: SpaceWindowRequest[] = [];
		const stop = onSpaceWindowRequest((request) => heard.push(request));
		requestSpaceWindow("held", { kind: "focus-pane", panelId: "pane-1" });
		stop();
		expect(heard).toEqual([
			{ spaceId: "held", action: { kind: "focus-pane", panelId: "pane-1" } },
		]);
	});
});

describe("what a window is asked to do in its Space", () => {
	const actions: SpaceWindowAction[] = [
		{ kind: "focus-pane", panelId: "pane-1" },
		{ kind: "open-agent", agentId: "agent-1" },
		{ kind: "open-terminal", terminal: { kind: "inherited" } },
		{ kind: "open-terminal", terminal: { kind: "local" } },
		{ kind: "open-terminal", terminal: { kind: "local", cwd: "/work/app" } },
		{ kind: "open-terminal", terminal: { kind: "ssh", hostId: "host-1" } },
		{
			kind: "open-terminal",
			terminal: { kind: "ssh", hostId: "host-1", hostName: "build", cwd: "/srv" },
		},
		{ kind: "open-browser", url: "" },
		{ kind: "open-browser", url: "https://example.com/" },
		{ kind: "open-mobile-simulator" },
		{ kind: "restore-file-pane", panelId: "file-1" },
	];

	it.each(actions.map((action) => [JSON.stringify(action), action] as const))(
		"reads %s",
		(_, action) => {
			expect(parseSpaceWindowActionRequest({ spaceId: "held", action })).toEqual({
				spaceId: "held",
				action,
			});
		},
	);

	it("keeps only what it knows", () => {
		expect(
			parseSpaceWindowActionRequest({
				spaceId: "held",
				replyWindowLabel: "main",
				action: {
					kind: "open-terminal",
					panelId: "pane-1",
					terminal: {
						kind: "ssh",
						hostId: "host-1",
						cwd: "/srv",
						commandLine: "echo typed",
						sessionId: "session-1",
					},
				},
			}),
		).toEqual({
			spaceId: "held",
			action: {
				kind: "open-terminal",
				terminal: { kind: "ssh", hostId: "host-1", cwd: "/srv" },
			},
		});
		expect(
			parseSpaceWindowActionRequest({
				spaceId: "held",
				action: { kind: "focus-pane", panelId: "pane-1", agentId: "agent-1" },
			}),
		).toEqual({ spaceId: "held", action: { kind: "focus-pane", panelId: "pane-1" } });
	});

	it.each([
		["nothing", undefined],
		["text", "held"],
		["no Space", { action: { kind: "open-mobile-simulator" } }],
		["an empty Space", { spaceId: "", action: { kind: "open-mobile-simulator" } }],
		["no action", { spaceId: "held" }],
		["an action it does not know", { spaceId: "held", action: { kind: "close-pane" } }],
		["a pane without an ID", { spaceId: "held", action: { kind: "focus-pane" } }],
		["a pane ID that is no text", { spaceId: "held", action: { kind: "focus-pane", panelId: 7 } }],
		[
			"a pane ID too long to be one",
			{ spaceId: "held", action: { kind: "restore-file-pane", panelId: "p".repeat(513) } },
		],
		["an agent without an ID", { spaceId: "held", action: { kind: "open-agent", agentId: "" } }],
		["a terminal that is not said", { spaceId: "held", action: { kind: "open-terminal" } }],
		[
			"a terminal it does not know",
			{ spaceId: "held", action: { kind: "open-terminal", terminal: { kind: "serial" } } },
		],
		[
			"a remote terminal without a host",
			{ spaceId: "held", action: { kind: "open-terminal", terminal: { kind: "ssh" } } },
		],
		[
			"a folder that is no text",
			{
				spaceId: "held",
				action: { kind: "open-terminal", terminal: { kind: "local", cwd: ["/work"] } },
			},
		],
		["an address that is no text", { spaceId: "held", action: { kind: "open-browser" } }],
		[
			"an address too long to be one",
			{ spaceId: "held", action: { kind: "open-browser", url: "u".repeat(8193) } },
		],
		[
			"a folder too long to be one",
			{
				spaceId: "held",
				action: {
					kind: "open-terminal",
					terminal: { kind: "local", cwd: "/".repeat(8193) },
				},
			},
		],
		[
			"a host name too long to be one",
			{
				spaceId: "held",
				action: {
					kind: "open-terminal",
					terminal: { kind: "ssh", hostId: "host-1", hostName: "h".repeat(8193) },
				},
			},
		],
	])("refuses %s", (_, value) => {
		expect(parseSpaceWindowActionRequest(value)).toBeUndefined();
	});
});
