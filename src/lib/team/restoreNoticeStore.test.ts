// @vitest-environment jsdom

import { beforeEach, describe, expect, it } from "vitest";
import { restoreIds, shownRestore } from "@/lib/team/restoreNotice";
import { useRestoreNoticeMemory } from "@/lib/team/restoreNoticeStore";
import type { TeamRestored } from "@/lib/team/teamModel";

const theo = { principal: "prn-theo", handle: "theo" };
const ada = { principal: "prn-ada", handle: "ada" };
const lostTheo: TeamRestored = { lost: [{ kind: "removal", person: theo, by: ada, action: "remove" }] };
const memory = useRestoreNoticeMemory.getState;
const putAway = () => memory().putAway.o ?? [];
const shows = (restored: TeamRestored) => shownRestore(restored, true, putAway()) !== undefined;

beforeEach(() => useRestoreNoticeMemory.setState({ putAway: {}, endSeen: {} }));

describe("what this device put away of a restore notice", () => {
	it("stays away while people answers still tell it, as after a start", () => {
		memory().putAwayAll("o", restoreIds(lostTheo));
		memory().told("o", restoreIds(lostTheo));
		expect(shows(lostTheo)).toBe(false);
	});

	it("is forgotten once an answer no longer tells it, so the same change lost once more is told again", () => {
		memory().putAwayAll("o", restoreIds(lostTheo));
		// Theo was removed again; the answer tells nothing.
		memory().told("o", []);
		expect(putAway()).toEqual([]);
		// Months later the host is restored from an old copy once more.
		expect(shows(lostTheo)).toBe(true);
	});

	it("keeps of what was put away only what is still told", () => {
		const both: TeamRestored = { lost: [...lostTheo.lost, { kind: "leave", person: ada }], sending: true };
		memory().putAwayAll("o", restoreIds(both));
		memory().told("o", restoreIds({ lost: [{ kind: "leave", person: ada }] }));
		expect(putAway()).toEqual(["leave:prn-ada"]);
		// A state that comes again is told again.
		expect(shows({ lost: [], sending: true })).toBe(true);
	});

	it("tells the end again once a notice came again", () => {
		memory().seeEnd("o");
		memory().told("o", []);
		expect(memory().endSeen.o).toBe(true);
		memory().told("o", restoreIds(lostTheo));
		expect(memory().endSeen.o).toBeUndefined();
	});
});
