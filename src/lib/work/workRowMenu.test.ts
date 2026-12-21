import { describe, expect, it } from "vitest";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Partial<Parameters<typeof workRowMenuEntries>[0]>) =>
	workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: true, ...context })
		.map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("mutes alerts for an agent of this app", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["pin", "mute", "hide", "delete"]);
		expect(actions({ appAgent: true, pinned: true, notificationsMuted: true })).toEqual(["unpin", "unmute", "hide", "delete"]);
	});

	it("offers session ID copying only in the header with an app session", () => {
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: true })).toEqual(["pin", "copySessionId"]);
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: false })).toEqual(["pin"]);
		expect(actions({ appAgent: false, inHeader: true, hasSessionId: true })).toEqual([]);
		expect(actions({ appAgent: true, hasSessionId: true })).toEqual(["pin", "hide", "delete"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false, unread: true })).toEqual(["read", "copy", "hide"]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true, unread: false, hidden: true }))
			.toEqual(["unread", "copy", "restore"]);
	});

	it("keeps a waiting request visible and opens only a bound window", () => {
		expect(actions({ appAgent: true, hasWindow: true, canHide: false, unread: true }))
			.toEqual(["pin", "read", "openWindow", "copy", "delete"]);
	});
});
