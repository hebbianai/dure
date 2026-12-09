import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("@/lib/ipc/dureBackend", () => ({ createDureBackendRequester: () => mocks.request }));

import { channelsTabShown, readTeamSpace } from "@/lib/team/teamSpace";

beforeEach(() => mocks.request.mockReset());

describe("the team space's one switch", () => {
	it("shows the tab only where the link may start and a workspace is joined or hosted here", () => {
		expect(channelsTabShown({ link: true, hosted: 0 }, 1)).toBe(true);
		expect(channelsTabShown({ link: true, hosted: 1 }, 0)).toBe(true);
		// No empty tab, and nothing where the link may not start.
		expect(channelsTabShown({ link: true, hosted: 0 }, 0)).toBe(false);
		expect(channelsTabShown({ link: false, hosted: 2 }, 3)).toBe(false);
	});

	it("reads the hub's word: the link, and how many workspaces it hosts", async () => {
		mocks.request.mockImplementation(async (operation: string) =>
			operation === "phone_hub.status"
				? { result: { features: ["host.v1", "team_link.v1"] } }
				: { result: { organizations: [{}, {}] } },
		);
		expect(await readTeamSpace()).toEqual({ link: true, hosted: 2 });
	});

	it("is off without the link, and unknown when the hub cannot say", async () => {
		mocks.request.mockResolvedValueOnce({ result: { features: ["host.v1"] } });
		expect(await readTeamSpace()).toEqual({ link: false, hosted: 0 });
		expect(mocks.request).toHaveBeenCalledTimes(1);
		// A hub that cannot say is asked again: not the same as off.
		mocks.request.mockRejectedValueOnce(new Error("no hub"));
		expect(await readTeamSpace()).toBeUndefined();
	});
});
