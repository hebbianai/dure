import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { workRowMenuEntries } from "@/lib/work/workRowMenu";

const actions = (context: Partial<Parameters<typeof workRowMenuEntries>[0]>) =>
	workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: true, roomBeside: true, ...context })
		.map((entry) => entry.action);

describe("a Work row's menu (#2965)", () => {
	it("mutes alerts for an agent of this app", () => {
		expect(actions({ appAgent: true, notificationsMuted: false })).toEqual(["pin", "openBeside", "mute", "hide", "delete"]);
		expect(actions({ appAgent: true, pinned: true, notificationsMuted: true })).toEqual(["unpin", "openBeside", "unmute", "hide", "delete"]);
	});

	it("offers session ID copying only in the header with an app session, and nothing beside there", () => {
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: true })).toEqual(["pin", "copySessionId"]);
		expect(actions({ appAgent: true, inHeader: true, hasSessionId: false })).toEqual(["pin"]);
		expect(actions({ appAgent: false, inHeader: true, hasSessionId: true })).toEqual([]);
		expect(actions({ appAgent: true, hasSessionId: true })).toEqual(["pin", "openBeside", "hide", "delete"]);
	});

	it("keeps the agent ID next to the ID offered in each menu, even before the first message", () => {
		expect(actions({ appAgent: true, hasAgentId: true, inHeader: true, hasSessionId: true }))
			.toEqual(["pin", "copySessionId", "copyAgentId"]);
		expect(actions({ appAgent: true, hasAgentId: true }))
			.toEqual(["pin", "openBeside", "copyAgentId", "hide", "delete"]);
		expect(actions({ hasAgentId: true, unread: false }))
			.toEqual(["unread", "openBeside", "copy", "copyAgentId", "hide"]);
	});

	it("offers nothing that needs the agent's record for an agent this app doesn't list", () => {
		expect(actions({ appAgent: false, unread: true })).toEqual(["read", "openBeside", "copy", "hide"]);
		// A mute known by chance still has no agent here to set it on.
		expect(actions({ appAgent: false, notificationsMuted: true, unread: false, hidden: true }))
			.toEqual(["unread", "openBeside", "copy", "restore"]);
	});

	it("says there is no room beside instead of offering it", () => {
		const [entry] = workRowMenuEntries({ appAgent: false, hasWindow: false, hidden: false, canHide: false, roomBeside: false });
		expect(entry).toEqual({ action: "openBeside", label: t("work.conversations.noRoomBeside"), disabled: true });
	});

	it("offers Resume first for an agent of this app that isn't running, and never in the title (#3407)", () => {
		const resumeLabel = t("common.resumeContinue");
		expect(actions({ appAgent: true, resumeLabel })).toEqual(["resume", "pin", "openBeside", "hide", "delete"]);
		expect(actions({ appAgent: false, resumeLabel })).toEqual(["openBeside", "hide"]);
		expect(workRowMenuEntries({ appAgent: true, resumeLabel, hasWindow: false, hidden: false, canHide: true, roomBeside: true })[0])
			.toEqual({ action: "resume", label: t("common.resumeContinue") });
	});

	it("offers a failed start its two ways out, and no agent's entries (#3532)", () => {
		expect(actions({ appAgent: false, failedStart: "retry", unread: false }))
			.toEqual(["retryStart", "unread", "openBeside", "copy", "hide", "removeStart"]);
		expect(actions({ appAgent: false, failedStart: "remove", unread: false }))
			.toEqual(["unread", "openBeside", "copy", "hide", "removeStart"]);
	});

	it("keeps a waiting request visible and opens only a bound window", () => {
		expect(actions({ appAgent: true, hasWindow: true, canHide: false, unread: true }))
			.toEqual(["pin", "read", "openBeside", "openWindow", "copy", "delete"]);
	});

	it("offers Move up and Move down right after Unpin only for pinned rows in the Pinned group (#5685)", () => {
		const entries = workRowMenuEntries({
			appAgent: true,
			pinned: true,
			pinMove: { up: false, down: true },
			hasWindow: false,
			hidden: false,
			canHide: true,
			roomBeside: true,
		});
		expect(entries.slice(0, 3)).toEqual([
			{ action: "unpin", label: t("workspace.pane.unpin") },
			{ action: "movePinUp", label: t("work.row.moveUp"), disabled: true },
			{ action: "movePinDown", label: t("work.row.moveDown"), disabled: false },
		]);
		// Never offered in the header dropdown or for unpinned rows.
		expect(
			actions({ appAgent: true, pinned: true, inHeader: true, pinMove: { up: true, down: true } }),
		).toEqual(["unpin"]);
		expect(
			actions({ appAgent: true, pinned: false, pinMove: { up: true, down: true } }),
		).toEqual(["pin", "openBeside", "hide", "delete"]);
	});
});
