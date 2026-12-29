import {
	type AutomationSchedule,
	scheduleDraft,
} from "@/lib/automations/scheduleContract";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { SchedulePutIntent, ScheduleSnapshot } from "@/lib/ipc/dureSchedule";

export interface RemovalPausedSnapshot {
	readonly authority: DureBackendRouteAuthorityV1;
	readonly schedules: readonly AutomationSchedule[];
}

export interface RemovalPausedResumeResult {
	readonly snapshot: RemovalPausedSnapshot | null;
	readonly failed: boolean;
}

export interface RemovalPausedScheduleClient {
	list(): Promise<ScheduleSnapshot>;
	put(
		intent: SchedulePutIntent,
		authority: DureBackendRouteAuthorityV1,
	): Promise<AutomationSchedule>;
}

/** Schedules currently disabled because an earlier backend removal paused them (#5213). */
export function removalPausedSchedulesOf(
	schedules: readonly AutomationSchedule[],
): AutomationSchedule[] {
	return schedules.filter(
		(schedule) => !schedule.enabled && schedule.pausedByRemoval === true,
	);
}

/** Reads removal-paused schedules from a backend. Returns `null` when the list
 * cannot be read so Settings hides the row rather than guessing or failing. */
export async function readRemovalPausedSchedules(
	client: Pick<RemovalPausedScheduleClient, "list">,
): Promise<RemovalPausedSnapshot | null> {
	try {
		const snapshot = await client.list();
		return {
			authority: snapshot.authority,
			schedules: removalPausedSchedulesOf(snapshot.schedules),
		};
	} catch {
		return null;
	}
}

function defaultIdempotencyKey(
	schedule: AutomationSchedule,
	attemptId: string,
): string {
	return `resume-removal-${schedule.scheduleId}-r${schedule.revision}-${attemptId}`;
}

/** Turns on only schedules whose `pausedByRemoval` is still set, each at the
 * exact revision read from the backend so a schedule changed meanwhile stays
 * off. On partial failure, schedules already turned on stay on and the fresh
 * remaining paused schedules are returned for another try. */
export async function resumeRemovalPausedSchedules(
	client: RemovalPausedScheduleClient,
	snapshot: RemovalPausedSnapshot,
	attemptId: string = crypto.randomUUID(),
): Promise<RemovalPausedResumeResult> {
	const targets = removalPausedSchedulesOf(snapshot.schedules);
	if (targets.length === 0) {
		return {
			snapshot: { authority: snapshot.authority, schedules: [] },
			failed: false,
		};
	}

	const succeededIds = new Set<string>();
	let anyFailed = false;

	for (const schedule of targets) {
		try {
			await client.put(
				{
					...scheduleDraft(schedule),
					enabled: true,
					schemaVersion: 1,
					scheduleId: schedule.scheduleId,
					expectedRevision: schedule.revision,
					idempotencyKey: defaultIdempotencyKey(schedule, attemptId),
				},
				snapshot.authority,
			);
			succeededIds.add(schedule.scheduleId);
		} catch {
			anyFailed = true;
		}
	}

	const refreshed = await readRemovalPausedSchedules(client);
	if (refreshed !== null) {
		return {
			snapshot: refreshed,
			// If a schedule changed meanwhile, its revision failed and re-read
			// confirms it is no longer paused by removal: no error remains.
			failed: anyFailed && refreshed.schedules.length > 0,
		};
	}

	// Re-read failed after attempting updates: keep only the schedules that
	// were not confirmed turned on so trying again retries just the rest.
	const remaining = targets.filter(
		(schedule) => !succeededIds.has(schedule.scheduleId),
	);
	return {
		snapshot: {
			authority: snapshot.authority,
			schedules: remaining,
		},
		failed: anyFailed || remaining.length > 0,
	};
}
