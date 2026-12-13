import { describe, expect, it } from "vitest";
import {
	byLabel,
	lostLines,
	personLabel,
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

	it("tells someone who is no owner that an owner can make the changes again, only where one could", () => {
		expect(tellsAnOwnerCan(restored, false)).toBe(true);
		expect(tellsAnOwnerCan(restored, true)).toBe(false);
		expect(
			tellsAnOwnerCan({ lost: [{ kind: "leave", person: bo }] }, false),
		).toBe(false);
		expect(tellsAnOwnerCan({ lost: [], cannotTell: true }, false)).toBe(false);
	});
});
