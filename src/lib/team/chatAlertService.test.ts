import { beforeEach, describe, expect, it, vi } from "vitest";

const { startChatAlertCatchUp } = vi.hoisted(() => ({
	startChatAlertCatchUp: vi.fn(() => () => {}),
}));
vi.mock("@/lib/team/chatAlertCatchUp", () => ({ startChatAlertCatchUp }));
vi.mock("@/lib/team/chatViews", () => ({
	followWindowChatViews: () => () => {},
	windowChatViews: { shows: () => false },
}));
vi.mock("@/lib/workspace/window/alertingWindow", () => ({
	isAlertingWindow: async () => true,
}));
vi.mock("@/lib/settings/notify", () => ({
	notifyPrefs: () => ({ enabled: true, teamMessages: true }),
	systemNotify: vi.fn(async () => ({})),
}));

import { installChatAlerts } from "@/lib/team/chatAlertService";
import { createPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";

const store = {
	getState: () => ({ workspaces: new Map(), read: true }),
	subscribe: () => () => {},
	observeWatched: () => () => {},
	readPeople: async () => {},
} as unknown as TeamClientStore;

const client = { query: vi.fn() } as unknown as TeamClient;
const paused = createPausedTeamClient({ workspaces: vi.fn() });

describe("installChatAlerts", () => {
	beforeEach(() => startChatAlertCatchUp.mockClear());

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
});
