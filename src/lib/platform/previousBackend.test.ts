import { describe, expect, it } from "vitest";
import type {
	PreviousBackend,
	PreviousBackendEnd,
	ShownPreviousBackend,
} from "@/lib/ipc/durePreviousBackend";
import {
	NO_PREVIOUS_BACKEND,
	previousBackendRuns,
	previousBackendView,
} from "@/lib/platform/previousBackend";

const TOKEN = "macos-proc-unique-v3:42:1765670400:12";
const hung: PreviousBackend = {
	state: "hung",
	release: "0.2.140",
	processId: 4242,
	startedAtMs: 1_765_670_400_000,
	executable: "/opt/dure/bin/dure-control-plane",
	checks: [{ check: "lock", ok: true, recorded: null, found: null }],
	process: TOKEN,
};
const shown = (
	backend: Partial<PreviousBackend>,
	end: PreviousBackendEnd | null = null,
): ShownPreviousBackend => ({
	appVersion: "0.2.144",
	backend: { ...hung, ...backend },
	end,
});

describe("what this computer's row shows", () => {
	it("is nothing while no older backend is in the way", () => {
		expect(previousBackendView(NO_PREVIOUS_BACKEND)).toBeNull();
		expect(previousBackendRuns(NO_PREVIOUS_BACKEND)).toBe(false);
	});

	it("offers an end only for the process every check held for", () => {
		expect(previousBackendView(shown({}))).toEqual({
			line: "state.hung",
			failedCheck: null,
			underWay: false,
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
				underWay: true,
				endable: null,
				details: false,
			});
	});

	it("says how an end went, and offers another only where it helps", () => {
		for (const end of ["changed", "backendStarting", "failed"] as const)
			expect(previousBackendView(shown({}, end))).toMatchObject({
				line: `end.${end}`,
				underWay: false,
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

	it("counts it as running until it is gone", () => {
		for (const end of [
			null,
			"asking",
			"ending",
			"answered",
			"stillRunning",
		] as const)
			expect(previousBackendRuns(shown({}, end))).toBe(true);
		for (const end of ["starting", "notStarted"] as const)
			expect(previousBackendRuns(shown({}, end))).toBe(false);
	});
});
