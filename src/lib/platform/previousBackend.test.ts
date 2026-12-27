import { describe, expect, it } from "vitest";
import {
	NO_PREVIOUS_BACKEND,
	previousBackendInTheWay,
	previousBackendView,
} from "@/lib/platform/previousBackend";
import { previousBackendFixture as shown } from "@/test/previousBackendFixture";

const TOKEN = shown().backend?.process;

describe("what this computer's row shows", () => {
	it("is nothing while no older backend is in the way", () => {
		expect(previousBackendView(NO_PREVIOUS_BACKEND)).toBeNull();
		expect(previousBackendInTheWay(NO_PREVIOUS_BACKEND)).toBe(false);
	});

	it("offers an end only for the process every check held for", () => {
		expect(previousBackendView(shown({}))).toEqual({
			line: "state.hung",
			failedCheck: null,
			endable: TOKEN,
			details: true,
		});
		for (const state of ["answers", "unreachable", "unverified"] as const)
			expect(previousBackendView(shown({ state }))).toMatchObject({
				line: `state.${state}`,
				endable: null,
				details: true,
			});
	});

	it("names the check that failed", () => {
		const view = previousBackendView(
			shown({
				state: "unverified",
				process: null,
				checks: [
					{ check: "process", ok: true, recorded: null, found: null },
					{ check: "start", ok: false, recorded: "1000", found: "5000" },
					{ check: "lock", ok: false, recorded: null, found: null },
				],
			}),
		);
		expect(view?.failedCheck).toBe("start");
	});

	it("offers nothing while an end is under way", () => {
		for (const end of ["asking", "ending", "starting", "answered"] as const)
			expect(previousBackendView(shown({}, end))).toMatchObject({
				line: `end.${end}`,
				endable: null,
				details: false,
			});
	});

	it("says that a terminal ends it, and offers nothing meanwhile", () => {
		const elsewhere = shown({ beingEnded: true });
		expect(elsewhere.underWay).toBe(true);
		expect(previousBackendView(elsewhere)).toMatchObject({
			line: "state.beingEnded",
			endable: null,
			details: false,
		});
		expect(previousBackendInTheWay(elsewhere)).toBe(true);
	});

	it("says how an end went, and offers another only where it helps", () => {
		for (const end of ["changed", "backendStarting", "failed"] as const)
			expect(previousBackendView(shown({}, end))).toMatchObject({
				line: `end.${end}`,
				endable: TOKEN,
				details: true,
			});
		// Of another process that can't be confirmed, only that is said.
		for (const end of ["changed", "backendStarting", "failed"] as const)
			expect(
				previousBackendView(shown({ state: "unverified", process: null }, end)),
			).toMatchObject({ line: "state.unverified", endable: null });
		expect(previousBackendView(shown({}, "stillRunning"))).toMatchObject({
			endable: null,
			details: true,
		});
		expect(previousBackendView(shown({}, "notStarted"))).toMatchObject({
			endable: null,
			details: false,
		});
	});

	it("counts it as in the way until it is gone, unless it just serves on", () => {
		for (const end of [
			null,
			"asking",
			"ending",
			"answered",
			"stillRunning",
		] as const)
			expect(previousBackendInTheWay(shown({}, end))).toBe(true);
		for (const end of ["starting", "notStarted"] as const)
			expect(previousBackendInTheWay(shown({}, end))).toBe(false);
		// It is healthy: the new one didn't start for a reason of its own.
		expect(previousBackendInTheWay(shown({ state: "answers" }))).toBe(false);
	});

	it("shows updatingData while the local store upgrades, unless an older backend is still in the way", () => {
		expect(previousBackendView(shown(null, null, false, true))).toEqual({
			line: "updatingData",
			failedCheck: null,
			endable: null,
			details: false,
		});
		expect(previousBackendView(shown({}, "starting", false, true))).toEqual({
			line: "updatingData",
			failedCheck: null,
			endable: null,
			details: false,
		});
		expect(previousBackendView(shown({}, "notStarted", false, true))).toEqual({
			line: "updatingData",
			failedCheck: null,
			endable: null,
			details: false,
		});
		// A hung older backend in the way keeps its own recovery actions.
		expect(previousBackendView(shown({}, null, false, true))).toMatchObject({
			line: "state.hung",
			endable: TOKEN,
			details: true,
		});
	});
});
