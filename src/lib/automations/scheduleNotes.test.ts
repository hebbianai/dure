import { afterEach, describe, expect, it, vi } from "vitest";
import type { AutomationSchedule, ScheduleOccurrence } from "@/lib/automations/scheduleContract";
import { readScheduleNotes, turnedOffBy, turnsOff } from "@/lib/automations/scheduleNotes";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import type { ScheduleSnapshot } from "@/lib/ipc/dureSchedule";

const questions = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	readFolderQuestions: questions,
}));

const schedule = (scheduleId: string, enabled: boolean, updatedAtMs = 100) =>
	({ scheduleId, enabled, updatedAtMs }) as AutomationSchedule;
const run = (updatedAtMs: number, errorCode?: string) => ({ updatedAtMs, errorCode }) as ScheduleOccurrence;
const DECLINED = "agent_spawn_folder_not_trusted";
const snapshot = (schedules: AutomationSchedule[], profileId = "local") =>
	({ authority: { profileId }, schedules, complete: true }) as unknown as ScheduleSnapshot;
const asks = (id: string | null, folder: string) =>
	({ folder, schedule: id && { id, name: id } }) as FolderQuestion;

afterEach(() => vi.restoreAllMocks());

describe("what a schedule's row says beside whether it is on", () => {
	it("was paused by Don't trust until something changes it again", () => {
		const skipped = run(130, "schedule_skipped_folder_question");
		expect(turnedOffBy(schedule("a", false), [skipped, run(100, DECLINED)])).toBe("not_trusted");
		expect(turnedOffBy(schedule("a", true), [run(100, DECLINED)])).toBeUndefined();
		expect(turnedOffBy(schedule("a", false, 200), [run(100, DECLINED)])).toBeUndefined();
		expect(turnedOffBy(schedule("a", false), [skipped])).toBeUndefined();
	});

	it("was paused by the end of the agent it sends its prompt to (#3508)", () => {
		const merged = run(130, "schedule_prompt_merged");
		expect(turnsOff(merged)).toBeUndefined();
		for (const gone of ["schedule_agent_ended", "schedule_agent_not_found"]) {
			expect(turnsOff(run(100, gone))).toBe("agent_gone");
			expect(turnedOffBy(schedule("a", false), [merged, run(100, gone)])).toBe("agent_gone");
			expect(turnedOffBy(schedule("a", false, 200), [run(100, gone)])).toBeUndefined();
		}
		expect(turnedOffBy(schedule("a", false), [merged, run(100)])).toBeUndefined();
	});

	it("keeps a pause over earlier runs and shows a pending folder question alongside it", async () => {
		const autoPause = { reason: "sign_in", atMs: 110 };
		const paused = { ...schedule("a", false, 110), autoPause };
		questions.mockResolvedValue([asks("a", "/work/one")]);
		const occurrences = vi.fn(async () => [run(110, DECLINED), run(100, "schedule_agent_ended")]);
		const notes = await readScheduleNotes({ occurrences }, snapshot([paused]));
		expect(notes.get("a")).toEqual({ kind: "automatic", ...autoPause, folder: "/work/one" });
		expect(occurrences).toHaveBeenCalledOnce();
		// A run by hand after a decline asks about the folder again.
		const declined = { ...schedule("a", false), autoPause: { ...autoPause, atMs: 90 } };
		expect((await readScheduleNotes({ occurrences }, snapshot([declined]))).get("a"))
			.toEqual({ kind: "waits", folder: "/work/one" });
		questions.mockResolvedValue([]);
		expect((await readScheduleNotes({ occurrences }, snapshot([declined]))).get("a"))
			.toEqual({ kind: "not_trusted" });
		const on = { ...paused, enabled: true };
		expect((await readScheduleNotes({ occurrences }, snapshot([on]))).size).toBe(0);
		const manual = schedule("a", false, 120);
		expect((await readScheduleNotes({ occurrences }, snapshot([manual]))).size).toBe(0);
	});

	it.each([
		[DECLINED, "not_trusted"],
		["schedule_agent_ended", "agent_gone"],
		["schedule_agent_not_found", "agent_gone"],
	])("gives a newer %s priority over an automatic pause, even after a paused edit", async (code, kind) => {
		questions.mockResolvedValue([]);
		const paused = { ...schedule("a", false, 120), autoPause: { reason: "folder_trust", atMs: 90 } };
		const occurrences = async () => [run(80, "schedule_skipped_folder_question"), run(100, code)];
		const notes = await readScheduleNotes({ occurrences }, snapshot([paused]));
		expect(notes.get("a")).toEqual({ kind });
	});

	it("names the folder one waits for, and reads the runs of paused ones only", async () => {
		questions.mockResolvedValue([asks("waits", "/work/one"), asks(null, "/work/two")]);
		const occurrences = vi.fn(async () => [run(100, DECLINED)]);
		const all = [schedule("waits", true), schedule("paused", false), schedule("on", true)];
		const notes = await readScheduleNotes({ occurrences }, snapshot(all));
		expect([...notes].sort()).toEqual([
			["paused", { kind: "not_trusted" }],
			["waits", { kind: "waits", folder: "/work/one" }],
		]);
		expect(occurrences.mock.calls).toEqual([["paused", expect.anything()]]);
	});

	it("says nothing of what it can't read, nor of another computer's schedules", async () => {
		vi.spyOn(console, "error").mockImplementation(() => undefined);
		questions.mockRejectedValue(new Error("gone"));
		const occurrences = vi.fn(async () => Promise.reject(new Error("gone")));
		expect((await readScheduleNotes({ occurrences }, snapshot([schedule("a", false)]))).size).toBe(0);
		questions.mockResolvedValue([asks("a", "/work/one")]);
		expect((await readScheduleNotes({ occurrences }, snapshot([schedule("a", true)], "server"))).size).toBe(0);
	});
});
