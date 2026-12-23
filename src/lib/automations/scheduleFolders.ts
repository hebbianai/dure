// What a schedule's row says of the question about its folder (#3460): the
// folder it waits for an answer about, or that Don't trust paused it.
import type { AutomationSchedule, ScheduleOccurrence } from "@/lib/automations/scheduleContract";
import { FOLDER_TRUST_DECLINED, readFolderQuestions } from "@/lib/ipc/dureFolderQuestions";
import type { ScheduleClient, ScheduleSnapshot } from "@/lib/ipc/dureSchedule";

export type ScheduleFolderNote =
	| { readonly kind: "waits"; readonly folder: string }
	| { readonly kind: "not_trusted" };

export type ScheduleFolderNotes = ReadonlyMap<string, ScheduleFolderNote>;

/** Whether the person's Don't trust paused the schedule. A later change to it,
 * such as pausing it by hand after resuming it, is newer than that run's end. */
export function pausedByDontTrust(
	schedule: AutomationSchedule,
	runs: readonly ScheduleOccurrence[],
): boolean {
	return (
		!schedule.enabled &&
		runs.some(
			(run) => run.errorCode === FOLDER_TRUST_DECLINED && run.updatedAtMs >= schedule.updatedAtMs,
		)
	);
}

async function waiting({ authority }: ScheduleSnapshot): Promise<ScheduleFolderNotes> {
	const notes = new Map<string, ScheduleFolderNote>();
	// Only this computer's backend asks through this app.
	if (authority.profileId !== "local") return notes;
	for (const { schedule, folder } of await readFolderQuestions())
		if (schedule) notes.set(schedule.id, { kind: "waits", folder });
	return notes;
}

/** The notes of the schedules that have one. What can't be read has none. */
export async function readScheduleFolderNotes(
	client: Pick<ScheduleClient, "occurrences">,
	snapshot: ScheduleSnapshot,
): Promise<ScheduleFolderNotes> {
	const unread = (error: unknown) => {
		console.error("[schedule folders]", error);
		return undefined;
	};
	const [waits, ...paused] = await Promise.all([
		waiting(snapshot).catch(unread),
		...snapshot.schedules
			.filter((schedule) => !schedule.enabled)
			.map(async (schedule) => {
				const runs = await client.occurrences(schedule.scheduleId, snapshot.authority).catch(unread);
				return runs && pausedByDontTrust(schedule, runs) ? schedule.scheduleId : undefined;
			}),
	]);
	const notes = new Map<string, ScheduleFolderNote>();
	for (const id of paused) if (id) notes.set(id, { kind: "not_trusted" });
	for (const [id, note] of waits ?? []) notes.set(id, note);
	return notes;
}
