import { describe, expect, it } from "vitest";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Parameters<typeof workRowMenuEntries>[0]) =>
	workRowMenuEntries(context).map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("offers the current pin and alert actions alongside Show in Space", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["pin", "showInSpace", "mute"]);
		expect(actions({ appAgent: true, pinned: true, notificationsMuted: true })).toEqual(["unpin", "showInSpace", "unmute"]);
	});

	it("offers session ID copying only in the header with an app session", () => {
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: true })).toEqual(["pin", "copySessionId"]);
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: false })).toEqual(["pin"]);
		expect(actions({ appAgent: false, inHeader: true, hasSessionId: true })).toEqual([]);
		expect(actions({ appAgent: true, hasSessionId: true })).toEqual(["pin", "showInSpace"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false })).toEqual([]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true })).toEqual([]);
	});
});
