import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { HUB_TEAM_SPACE_ANSWER_MS, hubTeamSpace, turnTeamChat } from "@/lib/ipc/teamClient";
import { channelsTabShown } from "@/lib/team/teamSpace";

beforeEach(() => mocks.invoke.mockReset());

describe("the team space's one switch", () => {
	it("shows the tab only where team chat is offered or on, and a workspace is joined or hosted here", () => {
		const on = { offered: true, link: true };
		expect(channelsTabShown({ ...on, hosted: 0 }, 1)).toBe(true);
		expect(channelsTabShown({ ...on, hosted: 1 }, 0)).toBe(true);
		// Off, it says so there, and turns it on.
		const off = { offered: true, link: false };
		expect(channelsTabShown({ ...off, hosted: 0 }, 1)).toBe(true);
		// No empty tab, and nothing where the switch is not offered.
		expect(channelsTabShown({ ...on, hosted: 0 }, 0)).toBe(false);
		expect(channelsTabShown({ ...off, hosted: 0 }, 0)).toBe(false);
		expect(channelsTabShown({ offered: false, link: false, hosted: 2 }, 3)).toBe(false);
	});

	it("reads the hub's word from the app's native side", async () => {
		mocks.invoke.mockResolvedValueOnce({ offered: true, link: true, hosted: 2 });
		expect(await hubTeamSpace()).toEqual({ offered: true, link: true, hosted: 2 });
		expect(mocks.invoke).toHaveBeenCalledWith("hub_team_space");
	});

	it("is off without the link, and unknown when the hub cannot say", async () => {
		mocks.invoke.mockResolvedValueOnce({ link: false, hosted: 0 });
		expect(await hubTeamSpace()).toEqual({ offered: false, link: false, hosted: 0 });
		// A hub that cannot say is asked again: not the same as off.
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await hubTeamSpace()).toBeUndefined();
		mocks.invoke.mockRejectedValueOnce(new Error("no plugin"));
		expect(await hubTeamSpace()).toBeUndefined();
	});

	it("is unknown when the hub does not answer in time, so it is asked again", async () => {
		vi.useFakeTimers();
		try {
			// A hub status call that hangs while the backend comes up.
			mocks.invoke.mockReturnValueOnce(new Promise(() => {}));
			const read = hubTeamSpace();
			await vi.advanceTimersByTimeAsync(HUB_TEAM_SPACE_ANSWER_MS);
			expect(await read).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});

	it("asks the native side to turn it, and says why it was not", async () => {
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await turnTeamChat(true)).toEqual({ taken: true });
		expect(mocks.invoke).toHaveBeenLastCalledWith("hub_team_link", { on: true });
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "switch" });
		expect(await turnTeamChat(false)).toEqual({ taken: false, notice: { reason: "hosting.switch" } });
	});
});
