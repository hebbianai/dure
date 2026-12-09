// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { TeamSpaceRoot, useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

afterEach(cleanup);

function Shown() {
	return <p>{useChannelsTabShown() ? "channels shown" : "no channels"}</p>;
}

describe("the team space root", () => {
	it("mounts no client and makes no team call where the backend's status has no team link", async () => {
		// A release's phone hub: hosting, and no team link; the window was left
		// on Channels.
		mocks.invoke.mockImplementation(async (command: string) =>
			command === "hub_team_space" ? { link: false, hosted: 0 } : undefined,
		);
		useWindowSidebarStore.getState().setTab("spaces");
		useWindowSidebarStore.getState().setTab("channels");
		render(
			<TeamSpaceRoot>
				<Shown />
			</TeamSpaceRoot>,
		);
		await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("hub_team_space"));
		// Let the status settle, then look again.
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.getByText("no channels")).toBeTruthy();
		const teamCalls = mocks.invoke.mock.calls.filter(([command]) => String(command).startsWith("plugin:team|"));
		expect(teamCalls).toEqual([]);
		expect(mocks.invoke.mock.calls.filter(([command]) => command === "hub_team_space")).toHaveLength(1);
		// The stored tab goes back to the deck, for everything that follows it.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});
});
