// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const space = vi.hoisted(() => ({
	says: undefined as { offered: boolean; link: boolean; hosted: number } | undefined,
	turn: vi.fn(async (_on: boolean): Promise<unknown> => ({ taken: true })),
}));
vi.mock("@/components/team/TeamSpaceRoot", () => ({ useTeamSpace: () => space.says, usePersonalSpace: () => undefined }));
vi.mock("@/lib/team/teamSpace", () => ({ teamSpace: { turn: space.turn } }));

import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamChannelsMainArea, TeamChannelsSidebar } from "@/components/team/flows/TeamFlowsEntry";
import { t } from "@/lib/i18n";
import type { TeamChannelsActions, TeamChannelsSnapshot } from "@/lib/team/teamModel";

beforeEach(() => {
	space.says = { offered: true, link: false, hosted: 1 };
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

/** The Channels tab as it is while team chat is off: the workspaces this
 * device keeps, and nothing read of them. */
function show(name?: string, { personal = false } = {}) {
	const snapshot: TeamChannelsSnapshot = {
		viewer: "prn-mina",
		organizations: [
			...(personal
				? [{ id: "org_mine", name: "Mina", personal: true, granted: ["organization.read", "conversation.create"] }]
				: []),
			{ id: "org_harbor_7f3a", ...(name ? { name } : {}), granted: [] },
		],
		organizationMembers: new Map(),
		directory: new Map(),
		conversations: new Map(),
		members: new Map(),
		messages: new Map(),
		milestones: new Map(),
	};
	render(
		<TeamChannelsProvider source={{ snapshot, actions: {} as TeamChannelsActions }}>
			<TeamChannelsSidebar />
			<TeamChannelsMainArea />
		</TeamChannelsProvider>,
	);
}

describe("the Channels tab while team chat is off", () => {
	it("says so, names the workspace, and lists no channels", () => {
		show("Harbor");
		expect(screen.getByText(t("team.space.off"))).toBeTruthy();
		expect(screen.getByText("Harbor")).toBeTruthy();
		expect(screen.queryByText(t("team.sidebar.channels"))).toBeNull();
		expect(screen.queryByText(t("team.sidebar.directMessages"))).toBeNull();
	});

	it("never shows an id, also of one it has no name for", () => {
		show();
		expect(document.body.textContent).not.toContain("org_harbor");
		expect(screen.getByText(t("team.workspace.unnamed"))).toBeTruthy();
	});

	it("turns it on with its one button, and says why when it can't", async () => {
		show("Harbor");
		const on = screen.getByRole("button", { name: t("team.space.turnOn") });
		space.turn.mockResolvedValueOnce({ taken: false, notice: { reason: "hosting.switch" } });
		await act(async () => {
			fireEvent.click(on);
		});
		expect(space.turn).toHaveBeenCalledWith(true);
		expect(screen.getByText(t("team.notice.hostingSwitch"))).toBeTruthy();
	});

	it("leaves the person's personal workspace as it is: it needs none of team chat", () => {
		show("Harbor", { personal: true });
		expect(screen.queryByText(t("team.space.off"))).toBeNull();
		expect(screen.getByText(t("team.sidebar.channels"))).toBeTruthy();
		expect(screen.getByRole("heading", { name: t("team.personal.start.title") })).toBeTruthy();
	});
});
