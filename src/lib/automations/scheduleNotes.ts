// What a schedule's row says beside whether it is on: the folder it waits for
// an answer about (#3460), or what turned it off without the person pausing
// it: their Don't trust, the end of the agent it sends its prompt to
// (#3508), or three scheduled runs without progress (#527).
import {
	AGENT_ENDED,
	AGENT_NOT_FOUND,
	type AutomationSchedule,
	type ScheduleOccurrence,
} from "@/lib/automations/scheduleContract";
import { FOLDER_TRUST_DECLINED, readFolderQuestions } from "@/lib/ipc/dureFolderQuestions";
import type { ScheduleClient, ScheduleSnapshot } from "@/lib/ipc/dureSchedule";

/** What turned a schedule off. */
export type TurnedOff = "not_trusted" | "agent_gone";

export type ScheduleNote =
	| { readonly kind: "waits"; readonly folder: string }
	| {
			readonly kind: "automatic";
			readonly reason: string;
			readonly atMs: number;
			readonly folder?: string;
	  }
	| { readonly kind: TurnedOff };

export type ScheduleNotes = ReadonlyMap<string, ScheduleNote>;

/** How a run ends that turns its schedule off. */
const TURNS_OFF: ReadonlyMap<string | undefined, TurnedOff> = new Map([
	[FOLDER_TRUST_DECLINED, "not_trusted"],
	[AGENT_ENDED, "agent_gone"],
	[AGENT_NOT_FOUND, "agent_gone"],
]);

/** What the run's end turned its schedule off for, where it did. */
export function turnsOff({
	errorCode,
}: Pick<ScheduleOccurrence, "errorCode">): TurnedOff | undefined {
	return TURNS_OFF.get(errorCode);
}

/** What turned the schedule off, where one of its runs did. A later change to
 * it, such as pausing it by hand after resuming it, is newer than that run's
 * end. */
export function turnedOffBy(
	schedule: AutomationSchedule,
	runs: readonly ScheduleOccurrence[],
): TurnedOff | undefined {
	if (schedule.enabled) return undefined;
	const last = runs.find(
		(run) => turnsOff(run) && run.updatedAtMs >= schedule.updatedAtMs,
	);
	return last && turnsOff(last);
}

/** The saved cause survives edits while paused. Resuming clears it. */
export function automaticPause(schedule: AutomationSchedule): ScheduleNote | undefined {
	if (schedule.enabled || !schedule.autoPause) return undefined;
	const { reason, atMs } = schedule.autoPause;
	return { kind: "automatic", reason, atMs };
}

async function waiting({ authority }: ScheduleSnapshot): Promise<ScheduleNotes> {
	const notes = new Map<string, ScheduleNote>();
	// Only this computer's backend asks through this app.
	if (authority.profileId !== "local") return notes;
	for (const { schedule, folder } of await readFolderQuestions())
		if (schedule) notes.set(schedule.id, { kind: "waits", folder });
	return notes;
}

/** The notes of the schedules that have one. What can't be read has none. */
export async function readScheduleNotes(
	client: Pick<ScheduleClient, "occurrences">,
	snapshot: ScheduleSnapshot,
): Promise<ScheduleNotes> {
	const unread = (error: unknown) => {
		console.error("[schedule notes]", error);
		return undefined;
	};
	const [waits, ...paused] = await Promise.all([
		waiting(snapshot).catch(unread),
		...snapshot.schedules
			.filter((schedule) => !schedule.enabled)
			.map(async (schedule) => {
				const pause = automaticPause(schedule);
				if (pause) return [schedule.scheduleId, pause] as const;
				const runs = await client.occurrences(schedule.scheduleId, snapshot.authority).catch(unread);
				const kind = runs && turnedOffBy(schedule, runs);
				return kind && ([schedule.scheduleId, { kind }] as const);
			}),
	]);
	const notes = new Map<string, ScheduleNote>(paused.filter((note) => note !== undefined));
	for (const [id, note] of waits ?? []) {
		const pause = notes.get(id);
		notes.set(
			id,
			pause?.kind === "automatic" && note.kind === "waits"
				? { ...pause, folder: note.folder }
				: note,
		);
	}
	return notes;
}
