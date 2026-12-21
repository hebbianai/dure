import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Partial<Parameters<typeof workRowMenuEntries>[0]>) =>
	workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: true, roomBeside: true, ...context })
		.map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("mutes alerts for an agent of this app", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["openBeside", "mute", "hide", "delete"]);
		expect(actions({ appAgent: true, notificationsMuted: true })).toEqual(["openBeside", "unmute", "hide", "delete"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false, unread: true })).toEqual(["read", "openBeside", "copy", "hide"]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true, unread: false, hidden: true }))
			.toEqual(["unread", "openBeside", "copy", "restore"]);
	});

	it("pins and unpins a row that names an agent, after its read mark", () => {
		expect(actions({ pinned: false, unread: true })).toEqual(["read", "pin", "openBeside", "copy", "hide"]);
		expect(actions({ appAgent: true, pinned: true })).toEqual(["unpin", "openBeside", "hide", "delete"]);
		// A conversation that names no agent has nothing to pin.
		expect(actions({ unread: true })).not.toContain("pin");
	});

	it("says there is no room beside instead of offering it", () => {
		const [entry] = workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: false, roomBeside: false });
		expect(entry).toEqual({ action: "openBeside", label: t("work.conversations.noRoomBeside"), disabled: true });
	});

	it("keeps a waiting request visible and opens only a bound window", () => {
		expect(actions({ appAgent: true, hasWindow: true, canHide: false, unread: true }))
			.toEqual(["read", "openBeside", "openWindow", "copy", "delete"]);
	});
});
