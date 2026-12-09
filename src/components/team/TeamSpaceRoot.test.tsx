// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), request: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));
vi.mock("@/lib/ipc/dureBackend", () => ({ createDureBackendRequester: () => mocks.request }));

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
		mocks.request.mockResolvedValue({ result: { features: ["host.v1"] } });
		useWindowSidebarStore.getState().setTab("spaces");
		useWindowSidebarStore.getState().setTab("channels");
		render(
			<TeamSpaceRoot>
				<Shown />
			</TeamSpaceRoot>,
		);
		await vi.waitFor(() => expect(mocks.request).toHaveBeenCalledWith("phone_hub.status", { schemaVersion: 1 }));
		// Let the status settle, then look again.
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.getByText("no channels")).toBeTruthy();
		const teamCalls = mocks.invoke.mock.calls.filter(([command]) => String(command).startsWith("plugin:team|"));
		expect(teamCalls).toEqual([]);
		expect(mocks.request).toHaveBeenCalledTimes(1);
		// The stored tab goes back to the deck, for everything that follows it.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});
});
