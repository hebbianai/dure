import { describe, expect, it } from "vitest";
import {
	byLabel,
	lostLines,
	personLabel,
	restoreIds,
	restoreStatus,
	shownRestore,
	tellsAnOwnerCan,
} from "@/lib/team/restoreNotice";
import type { TeamRestored } from "@/lib/team/teamModel";

const ada = { principal: "prn-ada", handle: "ada", name: "Ada" };
const bo = { principal: "prn-bo", handle: "bo" };

const restored: TeamRestored = {
	lost: [
		{ kind: "removal", person: bo, by: ada, action: "remove" },
		{ kind: "admission", person: ada, by: bo, action: "invite" },
		{ kind: "leave", person: bo },
	],
};

describe("the restore notice", () => {
	it("names people by their display name and handle, or their handle, and never by id", () => {
		expect(personLabel(ada)).toBe("Ada (@ada)");
		expect(personLabel(bo)).toBe("@bo");
		expect(byLabel(ada)).toBe("Ada");
		expect(byLabel(bo)).toBe("@bo");
		for (const line of lostLines(restored, true)) {
			expect(Object.values(line.values).join(" ")).not.toContain("prn-");
		}
	});

	it("says each lost change in the log's order, with what may be done about it where the workspace is managed from here", () => {
		expect(lostLines(restored, true)).toEqual([
			{
				key: "0:removal:prn-bo",
				id: "removal:prn-bo",
				text: "team.restore.removal",
				values: { person: "@bo", by: "Ada" },
				action: { kind: "remove", person: bo },
			},
			{
				key: "1:admission:prn-ada",
				id: "admission:prn-ada",
				text: "team.restore.admission",
				values: { person: "Ada (@ada)", by: "@bo" },
				action: { kind: "invite", person: ada },
			},
			{
				key: "2:leave:prn-bo",
				id: "leave:prn-bo",
				text: "team.restore.leave",
				values: { person: "@bo", by: "" },
			},
		]);
		expect(
			lostLines(restored, false).every((line) => line.action === undefined),
		).toBe(true);
	});

	it("can offer removal without offering an invitation in a restored question workspace", () => {
		const shown = shownRestore(restored, true, [], false);
		expect(shown?.lines.map((line) => line.action?.kind)).toEqual(["remove", undefined, undefined]);
	});

	it("tells someone who is no owner that an owner can make the changes again, only where one could", () => {
		expect(tellsAnOwnerCan(restored, false)).toBe(true);
		expect(tellsAnOwnerCan(restored, true)).toBe(false);
		expect(
			tellsAnOwnerCan({ lost: [{ kind: "leave", person: bo }] }, false),
		).toBe(false);
		expect(tellsAnOwnerCan({ lost: [], cannotTell: true }, false)).toBe(false);
	});

	it("shows what was not put away on this device, the changes with an action first, and what puts it all away", () => {
		const all = shownRestore({ ...restored, sending: true }, true, []);
		expect(all?.lines.map((line) => line.id)).toEqual(["removal:prn-bo", "admission:prn-ada", "leave:prn-bo"]);
		expect(all?.ids).toEqual(["removal:prn-bo", "admission:prn-ada", "leave:prn-bo", "status:sending"]);
		// Put away for these very changes: nothing shows, until a new one.
		expect(shownRestore({ ...restored, sending: true }, true, all?.ids ?? [])).toBeUndefined();
		const another = { kind: "leave" as const, person: { principal: "prn-cy", handle: "cy" } };
		expect(
			shownRestore({ lost: [...restored.lost, another] }, true, all?.ids ?? [])?.lines.map((line) => line.id),
		).toEqual(["leave:prn-cy"]);
		// One change an owner kept as it is leaves the list alone.
		expect(shownRestore(restored, true, ["removal:prn-bo"])?.lines.map((line) => line.id)).toEqual([
			"admission:prn-ada",
			"leave:prn-bo",
		]);
	});

	it("says where things stand in one sentence: what is given back, and that who is in may be out of date until then", () => {
		const sending = shownRestore({ lost: [], sending: true }, false, []);
		const unknown = shownRestore({ lost: [], cannotTell: true }, false, []);
		if (!sending || !unknown) throw new Error("nothing shown");
		expect(restoreStatus(sending, true)).toBe("team.restore.sendingOutOfDate");
		expect(restoreStatus(sending, false)).toBe("team.restore.sending");
		expect(restoreStatus(unknown, true)).toBe("team.restore.outOfDate");
		expect(restoreStatus(unknown, false)).toBeUndefined();
	});

	it("tells of the person's own changes, and of nobody left who can sign; what they may sign is never put away", () => {
		const eve = { principal: "prn-eve", handle: "eve" };
		const zed = { principal: "prn-zed", handle: "zed" };
		const own: TeamRestored = {
			lost: [],
			own: {
				state: "sign",
				changes: [{ kind: "removal", person: eve }],
				cannot: [{ change: { kind: "admission", person: zed, role: "member" }, why: "taken" }],
			},
			noOwnerLeft: true,
		};
		const shown = shownRestore(own, true, []);
		expect(shown?.own).toEqual(own.own);
		expect(shown?.noOwnerLeft).toBe(true);
		expect(shown?.ids).toEqual(["own:admission:prn-zed", "status:no-owner-left"]);
		// "Got it" puts away what can't be signed and the rest; what they may
		// sign stays, all of it, since the command signs all of it.
		expect(shownRestore(own, true, shown?.ids ?? [])).toEqual({
			lines: [],
			cannotTell: false,
			sending: false,
			own: { state: "sign", changes: [{ kind: "removal", person: eve }], cannot: [] },
			noOwnerLeft: false,
			ids: shown?.ids,
		});
		const notAnOwner: TeamRestored = { lost: [], own: { state: "notAnOwner", back: { by: "newInvite" } } };
		expect(shownRestore(notAnOwner, false, [])?.own).toEqual(notAnOwner.own);
		expect(shownRestore(notAnOwner, false, restoreIds(notAnOwner))).toBeUndefined();
		// While not everything beside the host's log was read, it says so.
		const unread: TeamRestored = { lost: [], own: { state: "unread" } };
		expect(shownRestore(unread, true, [])?.own).toEqual({ state: "unread" });
		expect(shownRestore(unread, true, restoreIds(unread))).toBeUndefined();
	});

});
