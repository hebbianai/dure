import { describe, expect, it, vi } from "vitest";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import {
	readRemovalPausedSchedules,
	removalPausedSchedulesOf,
	resumeRemovalPausedSchedules,
	type RemovalPausedScheduleClient,
} from "@/lib/settings/removalPausedSchedules";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const authority = testDureBackendRouteAuthority("backend-build", "g1", "build");

type RunTemplateSchedule = Extract<AutomationSchedule, { runTemplate: unknown }>;

function makeSchedule(
	overrides: Partial<RunTemplateSchedule> & { scheduleId: string },
): RunTemplateSchedule {
	return {
		schemaVersion: 1,
		revision: 3,
		name: overrides.scheduleId,
		enabled: false,
		expression: "0 9 * * *",
		timezone: "UTC",
		createdAtMs: 1,
		updatedAtMs: 2,
		runTemplate: {
			projectId: "proj-1",
			providerId: "claude",
			prompt: "Check status",
		},
		...overrides,
	};
}

describe("removalPausedSchedules", () => {
	it("selects only disabled schedules with pausedByRemoval set", () => {
		const pausedByRemoval = makeSchedule({
			scheduleId: "s-removal",
			enabled: false,
			pausedByRemoval: true,
		});
		const manualPause = makeSchedule({
			scheduleId: "s-manual",
			enabled: false,
		});
		const autoPaused = makeSchedule({
			scheduleId: "s-auto",
			enabled: false,
			autoPause: { reason: "usage_limit", atMs: 10 },
		});
		const enabled = makeSchedule({
			scheduleId: "s-enabled",
			enabled: true,
		});

		expect(
			removalPausedSchedulesOf([
				pausedByRemoval,
				manualPause,
				autoPaused,
				enabled,
			]),
		).toEqual([pausedByRemoval]);
	});

	it("returns null when the schedule list cannot be read", async () => {
		const client: Pick<RemovalPausedScheduleClient, "list"> = {
			list: vi.fn().mockRejectedValue(new Error("unreachable")),
		};
		expect(await readRemovalPausedSchedules(client)).toBeNull();
	});

	it("turns on only removal-paused schedules at their exact read revisions", async () => {
		const first = makeSchedule({
			scheduleId: "daily",
			revision: 7,
			pausedByRemoval: true,
		});
		const second = makeSchedule({
			scheduleId: "weekly",
			revision: 4,
			pausedByRemoval: true,
		});
		const manual = makeSchedule({
			scheduleId: "manual",
			revision: 2,
		});
		const put = vi.fn().mockImplementation(async (intent) => ({
			...first,
			scheduleId: intent.scheduleId,
			revision: intent.expectedRevision + 1,
			enabled: true,
			pausedByRemoval: undefined,
		}));
		const list = vi.fn().mockResolvedValue({
			authority,
			schedules: [
				{ ...first, revision: 8, enabled: true, pausedByRemoval: undefined },
				{ ...second, revision: 5, enabled: true, pausedByRemoval: undefined },
				manual,
			],
			complete: true,
		});

		const result = await resumeRemovalPausedSchedules(
			{ list, put },
			{ authority, schedules: [first, second, manual] },
			"try-1",
		);

		expect(put).toHaveBeenCalledTimes(2);
		expect(put).toHaveBeenNthCalledWith(
			1,
			expect.objectContaining({
				scheduleId: "daily",
				expectedRevision: 7,
				enabled: true,
				idempotencyKey: "resume-removal-try-1-0",
			}),
			authority,
		);
		expect(put).toHaveBeenNthCalledWith(
			2,
			expect.objectContaining({
				scheduleId: "weekly",
				expectedRevision: 4,
				enabled: true,
				idempotencyKey: "resume-removal-try-1-1",
			}),
			authority,
		);
		expect(result).toEqual({
			snapshot: { authority, schedules: [] },
			failed: false,
		});
	});

	it("leaves a schedule changed meanwhile off when its revision conflicts", async () => {
		const edited = makeSchedule({
			scheduleId: "daily",
			revision: 7,
			pausedByRemoval: true,
		});
		const put = vi
			.fn()
			.mockRejectedValue(new Error("schedule_revision_conflict"));
		const list = vi.fn().mockResolvedValue({
			authority,
			// Revision advanced to 8 and pausedByRemoval cleared by another edit.
			schedules: [makeSchedule({ scheduleId: "daily", revision: 8 })],
			complete: true,
		});

		const result = await resumeRemovalPausedSchedules(
			{ list, put },
			{ authority, schedules: [edited] },
			"try-conflict",
		);

		expect(put).toHaveBeenCalledWith(
			expect.objectContaining({ scheduleId: "daily", expectedRevision: 7 }),
			authority,
		);
		expect(result).toEqual({
			snapshot: { authority, schedules: [] },
			failed: false,
		});
	});

	it("keeps succeeded schedules on after a partial failure and lets retry resume the rest", async () => {
		const first = makeSchedule({
			scheduleId: "daily",
			revision: 7,
			pausedByRemoval: true,
		});
		const second = makeSchedule({
			scheduleId: "weekly",
			revision: 4,
			pausedByRemoval: true,
		});
		const put = vi
			.fn()
			.mockResolvedValueOnce({
				...first,
				revision: 8,
				enabled: true,
				pausedByRemoval: undefined,
			})
			.mockRejectedValueOnce(new Error("temporary"))
			.mockResolvedValueOnce({
				...second,
				revision: 5,
				enabled: true,
				pausedByRemoval: undefined,
			});
		const list = vi
			.fn()
			.mockResolvedValueOnce({
				authority,
				schedules: [
					{ ...first, revision: 8, enabled: true, pausedByRemoval: undefined },
					second,
				],
				complete: true,
			})
			.mockResolvedValueOnce({
				authority,
				schedules: [
					{ ...first, revision: 8, enabled: true, pausedByRemoval: undefined },
					{ ...second, revision: 5, enabled: true, pausedByRemoval: undefined },
				],
				complete: true,
			});

		const firstTry = await resumeRemovalPausedSchedules(
			{ list, put },
			{ authority, schedules: [first, second] },
			"try-1",
		);
		expect(firstTry).toEqual({
			snapshot: { authority, schedules: [second] },
			failed: true,
		});

		const secondTry = await resumeRemovalPausedSchedules(
			{ list, put },
			firstTry.snapshot!,
			"try-2",
		);
		expect(put).toHaveBeenCalledTimes(3);
		expect(put).toHaveBeenLastCalledWith(
			expect.objectContaining({
				scheduleId: "weekly",
				expectedRevision: 4,
				enabled: true,
				idempotencyKey: "resume-removal-try-2-0",
			}),
			authority,
		);
		expect(secondTry).toEqual({
			snapshot: { authority, schedules: [] },
			failed: false,
		});
	});

	it("retains only unconfirmed schedules if re-read fails after partial failure", async () => {
		const first = makeSchedule({
			scheduleId: "daily",
			revision: 7,
			pausedByRemoval: true,
		});
		const second = makeSchedule({
			scheduleId: "weekly",
			revision: 4,
			pausedByRemoval: true,
		});
		const put = vi
			.fn()
			.mockResolvedValueOnce({
				...first,
				revision: 8,
				enabled: true,
				pausedByRemoval: undefined,
			})
			.mockRejectedValueOnce(new Error("temporary"));
		const list = vi.fn().mockRejectedValue(new Error("network down"));

		const result = await resumeRemovalPausedSchedules(
			{ list, put },
			{ authority, schedules: [first, second] },
			"try-1",
		);

		expect(result).toEqual({
			snapshot: { authority, schedules: [second] },
			failed: true,
		});
	});

	it("keeps idempotency keys well under 160 bytes even for max-length schedule IDs", async () => {
		const longId = "s".repeat(160);
		const schedule = makeSchedule({
			scheduleId: longId,
			revision: 12,
			pausedByRemoval: true,
		});
		const put = vi.fn().mockResolvedValue({
			...schedule,
			revision: 13,
			enabled: true,
			pausedByRemoval: undefined,
		});
		const list = vi.fn().mockResolvedValue({
			authority,
			schedules: [],
			complete: true,
		});

		await resumeRemovalPausedSchedules(
			{ list, put },
			{ authority, schedules: [schedule] },
		);

		const key = put.mock.calls[0][0].idempotencyKey as string;
		expect(key.length).toBeLessThanOrEqual(80);
	});
});
