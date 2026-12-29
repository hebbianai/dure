// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CatchUpPorts } from "@/lib/team/chatAlertCatchUp";

const {
	startChatAlertCatchUp,
	notifyPrefs,
	createChatAlertNotifier,
	writeAlertMarks,
} = vi.hoisted(() => ({
	startChatAlertCatchUp: vi.fn((_ports: CatchUpPorts) => () => {}),
	notifyPrefs: vi.fn(() => ({ enabled: true, teamMessages: true, agentMessage: true })),
	createChatAlertNotifier: vi.fn((_ports: {
		keep: (
			organization: string,
			kept: {
				marks?: ReadonlyMap<string, number>;
				alerted?: readonly { conversation: string; seq: number }[];
			},
		) => void;
	}) => ({
		observe: () => {},
		recheck: () => {},
		stop: () => {},
		catchUp: () => {},
		hold: () => {},
	})),
	writeAlertMarks: vi.fn(),
}));
vi.mock("@/lib/team/chatAlertCatchUp", () => ({ startChatAlertCatchUp }));
vi.mock("@/lib/team/chatAlertNotifier", () => ({ createChatAlertNotifier }));
vi.mock("@/lib/team/chatAlertMarks", () => ({
	pruneAlertMarks: vi.fn(),
	readAlertMarks: vi.fn(() => undefined),
	writeAlertMarks,
}));
vi.mock("@/lib/team/chatViews", () => ({
	followWindowChatViews: () => () => {},
	windowChatViews: { shows: () => false },
}));
vi.mock("@/lib/workspace/window/alertingWindow", () => ({
	isAlertingWindow: async () => true,
}));
vi.mock("@/lib/settings/notify", () => ({
	notifyPrefs,
	systemNotify: vi.fn(async () => ({})),
	systemWithdraw: vi.fn(),
}));

import { checkpointWindowWork } from "@/lib/persistence/windowWorkCheckpoint";
import { installChatAlerts } from "@/lib/team/chatAlertService";
import { createPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";

const workspaces = new Map([
	[
		"org-1",
		{
			listed: new Map([
				["c1", {}],
				["c2", {}],
			]),
		},
	],
]);

const store = {
	getState: () => ({ workspaces, read: true }),
	subscribe: () => () => {},
	observeWatched: () => () => {},
	readPeople: async () => {},
} as unknown as TeamClientStore;

const client = { query: vi.fn() } as unknown as TeamClient;
const paused = createPausedTeamClient({ workspaces: vi.fn() });

describe("installChatAlerts", () => {
	beforeEach(() => {
		startChatAlertCatchUp.mockClear();
		createChatAlertNotifier.mockClear();
		writeAlertMarks.mockClear();
	});

	afterEach(() => {
		vi.useRealTimers();
	});

	it("follows teamMessages independently of agent messages", () => {
		const stop = installChatAlerts(store, client);
		const { wanted } = startChatAlertCatchUp.mock.calls[0][0];
		notifyPrefs.mockReturnValueOnce({ enabled: true, teamMessages: false, agentMessage: true });
		expect(wanted()).toBe(false);
		notifyPrefs.mockReturnValueOnce({ enabled: true, teamMessages: true, agentMessage: false });
		expect(wanted()).toBe(true);
		stop();
	});

	it("alerts nothing while team chat is off, and once it is on again only marks at first", () => {
		installChatAlerts(store, client)();
		expect(startChatAlertCatchUp).toHaveBeenLastCalledWith(
			expect.objectContaining({ marksFirst: false }),
		);
		installChatAlerts(store, paused)();
		expect(startChatAlertCatchUp).toHaveBeenCalledTimes(1);
		installChatAlerts(store, client)();
		expect(startChatAlertCatchUp).toHaveBeenLastCalledWith(
			expect.objectContaining({ marksFirst: true }),
		);
		// Only the first time after it was off.
		installChatAlerts(store, client)();
		expect(startChatAlertCatchUp).toHaveBeenLastCalledWith(
			expect.objectContaining({ marksFirst: false }),
		);
	});

	it("flushes first-run marks immediately, throttles sustained bursts on a fixed 2s window, flushes alerts immediately, and flushes on checkpoint/pagehide/stop", async () => {
		vi.useFakeTimers();
		const stop = installChatAlerts(store, client);
		const { keep } = createChatAlertNotifier.mock.calls[0][0];

		// First run (no stored marks yet) flushes immediately so a watch refresh
		// within 2s observes initialized marks.
		keep("org-1", { marks: new Map([["c1", 1]]) });
		expect(writeAlertMarks).toHaveBeenCalledTimes(1);
		expect(writeAlertMarks.mock.calls[0][1].marks).toEqual(new Map([["c1", 1]]));

		// Sustained burst after initialization: messages every 500ms for 4.5s ->
		// must flush at 2s and 4s (never starved by debounce reset) with merged marks.
		for (let step = 2; step <= 10; step += 1) {
			keep("org-1", { marks: new Map([["c1", step]]) });
			vi.advanceTimersByTime(500);
		}
		expect(writeAlertMarks).toHaveBeenCalledTimes(3);
		expect(writeAlertMarks.mock.calls[1][1].marks).toEqual(new Map([["c1", 5]]));
		expect(writeAlertMarks.mock.calls[2][1].marks).toEqual(new Map([["c1", 9]]));

		// Delivered alert flushes immediately and merges pending marks (c1: 10).
		keep("org-1", {
			marks: new Map([["c2", 3]]),
			alerted: [{ conversation: "c2", seq: 4 }],
		});
		expect(writeAlertMarks).toHaveBeenCalledTimes(4);
		expect(writeAlertMarks.mock.calls[3][1]).toEqual({
			marks: new Map([
				["c1", 10],
				["c2", 3],
			]),
			alerted: [{ conversation: "c2", seq: 4 }],
		});

		// Window checkpoint flushes pending marks immediately.
		keep("org-1", { marks: new Map([["c1", 11]]) });
		expect(writeAlertMarks).toHaveBeenCalledTimes(4);
		const resume = await checkpointWindowWork();
		resume();
		expect(writeAlertMarks).toHaveBeenCalledTimes(5);
		expect(writeAlertMarks.mock.calls[4][1].marks).toEqual(new Map([["c1", 11]]));

		// pagehide flushes pending marks immediately.
		keep("org-1", { marks: new Map([["c1", 12]]) });
		window.dispatchEvent(new Event("pagehide"));
		expect(writeAlertMarks).toHaveBeenCalledTimes(6);
		expect(writeAlertMarks.mock.calls[5][1].marks).toEqual(new Map([["c1", 12]]));

		// stop() flushes pending marks immediately.
		keep("org-1", { marks: new Map([["c1", 13]]) });
		stop();
		expect(writeAlertMarks).toHaveBeenCalledTimes(7);
		expect(writeAlertMarks.mock.calls[6][1].marks).toEqual(new Map([["c1", 13]]));
	});
});
