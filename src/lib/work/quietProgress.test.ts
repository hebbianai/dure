import { describe, expect, it } from "vitest";
import {
	QUIET_PROGRESS_AFTER_MS,
	quietProgressDetail,
	unansweredStretchSinceMs,
} from "@/lib/work/quietProgress";

const msg = (author: string, createdAtMs: number, threadRoot?: number) => ({
	author,
	createdAtMs,
	...(threadRoot === undefined ? {} : { threadRoot }),
});

describe("unansweredStretchSinceMs", () => {
	it("preserves the first unanswered person message when follow-ups arrive in the same turn", () => {
		expect(
			unansweredStretchSinceMs(
				[msg("agent", 1_000), msg("me", 10_000), msg("me", 90_000), msg("me", 140_000)],
				"me",
			),
		).toBe(10_000);
	});

	it("ignores threaded replies and returns undefined once the agent answered", () => {
		expect(
			unansweredStretchSinceMs([msg("me", 10_000), msg("agent", 20_000, 1), msg("me", 80_000)], "me"),
		).toBe(10_000);
		expect(unansweredStretchSinceMs([msg("me", 10_000), msg("agent", 20_000)], "me")).toBeUndefined();
		expect(unansweredStretchSinceMs(undefined, "me")).toBeUndefined();
	});
});

describe("quietProgressDetail", () => {
	const responding = { kind: "responding" as const, display: "working" as const, sinceMs: 1_000 };
	const afterMinute = 1_000 + QUIET_PROGRESS_AFTER_MS;

	it("waits until about a minute and stays silent while the side pane is open", () => {
		const progress = { summary: "Found retry loop bug.", updatedAtMs: 50_000, activityAtMs: 55_000 };
		expect(
			quietProgressDetail({
				now: responding,
				sideOpen: false,
				progress,
				stretchSinceMs: 1_000,
				nowMs: afterMinute - 1,
			}),
		).toBeUndefined();
		expect(
			quietProgressDetail({
				now: responding,
				sideOpen: true,
				progress,
				stretchSinceMs: 1_000,
				nowMs: afterMinute + 10_000,
			}),
		).toBeUndefined();
	});

	it("prefers complete person-facing finding, then reported step, then last verified activity age", () => {
		expect(
			quietProgressDetail({
				now: { ...responding, reported: "Running checks" },
				sideOpen: false,
				progress: { summary: "Root cause is in worker.rs; patching now.", updatedAtMs: 65_000, activityAtMs: 65_000 },
				stretchSinceMs: 1_000,
				nowMs: 70_000,
			}),
		).toEqual({
			kind: "finding",
			text: "Root cause is in worker.rs; patching now.",
			updatedAtMs: 65_000,
		});

		expect(
			quietProgressDetail({
				now: { ...responding, reported: "Running checks" },
				sideOpen: false,
				progress: { activityAtMs: 65_000 },
				stretchSinceMs: 1_000,
				nowMs: 70_000,
			}),
		).toEqual({ kind: "step", text: "Running checks" });

		expect(
			quietProgressDetail({
				now: responding,
				sideOpen: false,
				progress: { activityAtMs: 65_000 },
				stretchSinceMs: 1_000,
				nowMs: 125_000,
			}),
		).toEqual({ kind: "activity", atMs: 65_000, nowMs: 125_000 });
	});

	it("falls back to live-observed activity when backend progress is absent and yields to waits or unconfirmed", () => {
		expect(
			quietProgressDetail({
				now: responding,
				sideOpen: false,
				progress: undefined,
				stretchSinceMs: 1_000,
				liveActivityAtMs: 62_000,
				nowMs: 130_000,
			}),
		).toEqual({ kind: "activity", atMs: 62_000, nowMs: 130_000 });

		expect(
			quietProgressDetail({
				now: { ...responding, unconfirmed: true },
				sideOpen: false,
				progress: { summary: "Should not mask unconfirmed" },
				stretchSinceMs: 1_000,
				nowMs: 130_000,
			}),
		).toBeUndefined();

		expect(
			quietProgressDetail({
				now: { kind: "waits", display: "blocked", reported: "Approve bash" },
				sideOpen: false,
				progress: { summary: "Finding" },
				stretchSinceMs: 1_000,
				nowMs: 130_000,
			}),
		).toBeUndefined();
	});
});
