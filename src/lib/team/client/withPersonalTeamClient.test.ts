import { describe, expect, it, vi } from "vitest";
import { createPausedTeamClient, isPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { withPersonalTeamClient } from "@/lib/team/client/withPersonalTeamClient";

function fakeClient(ids: string[], name: string): TeamClient {
	const said = async () => ({ refused: { reason: name } });
	return {
		workspaces: vi.fn(async () => ids.map((id) => ({ id, principal: `prn-${name}` }))),
		query: vi.fn(said),
		command: vi.fn(said),
		watch: vi.fn(() => () => {}),
		resetMemory: vi.fn(said),
		signAgain: vi.fn(said),
		hello: vi.fn(said),
		unsent: vi.fn(said),
		tryAgain: vi.fn(said),
		tryAllAgain: vi.fn(said),
		takeDown: vi.fn(said),
	};
}

describe("the personal workspace's client beside the team link's", () => {
	it("lists the personal workspace first, and only once", async () => {
		const mine = fakeClient(["org-mine"], "mine");
		const team = fakeClient(["org-harbor", "org-mine"], "team");
		const both = withPersonalTeamClient({ organization: "org-mine", client: mine }, team);
		expect((await both.workspaces()).map((each) => [each.id, each.principal])).toEqual([
			["org-mine", "prn-mine"],
			["org-harbor", "prn-team"],
		]);
	});

	it("sends each call to the client that holds the workspace it names", async () => {
		const mine = fakeClient(["org-mine"], "mine");
		const team = fakeClient(["org-harbor"], "team");
		const both = withPersonalTeamClient({ organization: "org-mine", client: mine }, team);
		expect(await both.query("org-mine", { read: "people" })).toEqual({ refused: { reason: "mine" } });
		expect(await both.query("org-harbor", { read: "people" })).toEqual({ refused: { reason: "team" } });
		expect(await both.hello("org-harbor")).toEqual({ refused: { reason: "team" } });
		both.watch("org-mine", () => {});
		expect(mine.watch).toHaveBeenCalledTimes(1);
		expect(team.watch).not.toHaveBeenCalled();
	});

	it("lets go of a kept post where it is kept, and nowhere for a client that keeps none", async () => {
		const letGo = vi.fn(async () => {});
		const mine = { ...fakeClient(["org-mine"], "mine"), letGo };
		const both = withPersonalTeamClient({ organization: "org-mine", client: mine }, fakeClient(["org-harbor"], "team"));
		await both.letGo?.("org-mine", "c-1");
		await both.letGo?.("org-harbor", "c-2");
		expect(letGo.mock.calls).toEqual([["org-mine", "c-1"]]);
	});

	it("hears of unsent posts where they are kept, and of none from a client that keeps none", () => {
		const stop = vi.fn();
		const onUnsent = vi.fn(() => stop);
		const mine = { ...fakeClient(["org-mine"], "mine"), onUnsent };
		const both = withPersonalTeamClient({ organization: "org-mine", client: mine }, fakeClient(["org-harbor"], "team"));
		const listener = () => {};
		both.onUnsent?.("org-mine", listener)();
		both.onUnsent?.("org-harbor", listener)();
		expect(onUnsent.mock.calls).toEqual([["org-mine", listener]]);
		expect(stop).toHaveBeenCalledTimes(1);
	});

	it("holds nothing else without team chat", async () => {
		const mine = fakeClient(["org-mine"], "mine");
		const alone = withPersonalTeamClient({ organization: "org-mine", client: mine });
		expect((await alone.workspaces()).map((each) => each.id)).toEqual(["org-mine"]);
		expect(await alone.command("org-harbor", { do: "mark_read", conversation: "cnv-ops", seq: 1 })).toEqual({
			refused: { reason: "unknown_organization" },
		});
		expect(mine.command).not.toHaveBeenCalled();
		expect(isPausedTeamClient(alone)).toBe(false);
	});

	it("is still team chat's paused client while team chat is off: nothing alerts", () => {
		const mine = fakeClient(["org-mine"], "mine");
		const paused = createPausedTeamClient(fakeClient(["org-harbor"], "team"));
		expect(isPausedTeamClient(withPersonalTeamClient({ organization: "org-mine", client: mine }, paused))).toBe(true);
		expect(
			isPausedTeamClient(withPersonalTeamClient({ organization: "org-mine", client: mine }, fakeClient([], "team"))),
		).toBe(false);
	});
});
