import { beforeEach, describe, expect, it, vi } from "vitest";

const { startChatAlertCatchUp } = vi.hoisted(() => ({
	startChatAlertCatchUp: vi.fn(() => () => {}),
}));
vi.mock("@/lib/team/chatAlertCatchUp", () => ({ startChatAlertCatchUp }));
vi.mock("@/lib/team/chatViews", () => ({
	listenChatViews: () => () => {},
	windowChatViews: { shows: () => false },
}));
vi.mock("@/lib/workspace/window/alertingWindow", () => ({
	isAlertingWindow: async () => true,
}));
vi.mock("@/lib/settings/notify", () => ({
	notifyPrefs: () => ({ enabled: true, teamMessages: true }),
	systemNotify: vi.fn(async () => ({})),
}));

import type { CatchUpPorts } from "@/lib/team/chatAlertCatchUp";
import { installChatAlerts } from "@/lib/team/chatAlertService";
import {
	createPausedTeamClient,
	pausedLike,
} from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";

/** A team workspace and this computer's personal one. */
const store = {
	getState: () => ({
		workspaces: new Map([
			["org-team", { workspace: { id: "org-team", principal: "me" } }],
			[
				"org-mine",
				{ workspace: { id: "org-mine", principal: "me", personal: true } },
			],
		]),
		read: true,
	}),
	subscribe: () => () => {},
	observeWatched: () => () => {},
	readPeople: async () => {},
} as unknown as TeamClientStore;

const client = { query: vi.fn() } as unknown as TeamClient;
const paused = createPausedTeamClient({ workspaces: vi.fn() });
const pausedBesidePersonal = pausedLike({
	query: vi.fn(),
} as unknown as TeamClient);

/** Whether the last catch-up started only marks at first in `organization`. */
function marksFirst(organization: string): boolean {
	const [ports] = startChatAlertCatchUp.mock.lastCall as unknown as [
		CatchUpPorts,
	];
	return ports.marksFirst?.(organization) === true;
}

describe("installChatAlerts", () => {
	beforeEach(() => startChatAlertCatchUp.mockClear());

	it("alerts nothing while team chat is off, and once it is on again only marks at first", () => {
		installChatAlerts(store, client)();
		expect(marksFirst("org-team")).toBe(false);
		installChatAlerts(store, paused)();
		expect(startChatAlertCatchUp).toHaveBeenCalledTimes(1);
		installChatAlerts(store, client)();
		expect(marksFirst("org-team")).toBe(true);
		// Only the first time after it was off.
		installChatAlerts(store, client)();
		expect(marksFirst("org-team")).toBe(false);
	});

	it("alerts the personal workspace while team chat is off, and does not only mark there once team chat is on again", () => {
		installChatAlerts(store, pausedBesidePersonal)();
		expect(startChatAlertCatchUp).toHaveBeenCalledTimes(1);
		expect(marksFirst("org-mine")).toBe(false);
		installChatAlerts(store, client)();
		expect(marksFirst("org-team")).toBe(true);
		expect(marksFirst("org-mine")).toBe(false);
		installChatAlerts(store, client)();
		expect(marksFirst("org-team")).toBe(false);
	});
});
