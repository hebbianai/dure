import { describe, expect, it } from "vitest";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Partial<Parameters<typeof workRowMenuEntries>[0]>) =>
	workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: true, ...context })
		.map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("shows an agent of this app in its Space and mutes its alerts", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["openBeside", "showInSpace", "mute", "hide", "delete"]);
		expect(actions({ appAgent: true, notificationsMuted: true })).toEqual(["openBeside", "showInSpace", "unmute", "hide", "delete"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false, unread: true })).toEqual(["read", "openBeside", "copy", "hide"]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true, unread: false, hidden: true }))
			.toEqual(["unread", "openBeside", "copy", "restore"]);
	});

	it("keeps a waiting request visible and opens only a bound window", () => {
		expect(actions({ appAgent: true, hasWindow: true, canHide: false, unread: true }))
			.toEqual(["read", "openBeside", "openWindow", "showInSpace", "copy", "delete"]);
	});
});
