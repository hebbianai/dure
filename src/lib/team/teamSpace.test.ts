import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { HUB_TEAM_SPACE_ANSWER_MS } from "@/lib/ipc/teamClient";
import { channelsTabShown, readTeamSpace } from "@/lib/team/teamSpace";

beforeEach(() => mocks.invoke.mockReset());

describe("the team space's one switch", () => {
	it("shows the tab only where the link may start and a workspace is joined or hosted here", () => {
		expect(channelsTabShown({ link: true, hosted: 0 }, 1)).toBe(true);
		expect(channelsTabShown({ link: true, hosted: 1 }, 0)).toBe(true);
		// No empty tab, and nothing where the link may not start.
		expect(channelsTabShown({ link: true, hosted: 0 }, 0)).toBe(false);
		expect(channelsTabShown({ link: false, hosted: 2 }, 3)).toBe(false);
	});

	it("reads the hub's word from the app's native side", async () => {
		mocks.invoke.mockResolvedValueOnce({ link: true, hosted: 2 });
		expect(await readTeamSpace()).toEqual({ link: true, hosted: 2 });
		expect(mocks.invoke).toHaveBeenCalledWith("hub_team_space");
	});

	it("is off without the link, and unknown when the hub cannot say", async () => {
		mocks.invoke.mockResolvedValueOnce({ link: false, hosted: 0 });
		expect(await readTeamSpace()).toEqual({ link: false, hosted: 0 });
		// A hub that cannot say is asked again: not the same as off.
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await readTeamSpace()).toBeUndefined();
		mocks.invoke.mockRejectedValueOnce(new Error("no plugin"));
		expect(await readTeamSpace()).toBeUndefined();
	});

	it("is unknown when the hub does not answer in time, so it is asked again", async () => {
		vi.useFakeTimers();
		try {
			// A hub status call that hangs while the backend comes up.
			mocks.invoke.mockReturnValueOnce(new Promise(() => {}));
			const read = readTeamSpace();
			await vi.advanceTimersByTimeAsync(HUB_TEAM_SPACE_ANSWER_MS);
			expect(await read).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});
});
