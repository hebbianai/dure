import { describe, expect, it } from "vitest";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Parameters<typeof workRowMenuEntries>[0]) =>
	workRowMenuEntries(context).map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("shows an agent of this app in its Space and mutes its alerts", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["showInSpace", "mute"]);
		expect(actions({ appAgent: true, notificationsMuted: true })).toEqual(["showInSpace", "unmute"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false })).toEqual([]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true })).toEqual([]);
	});
});
