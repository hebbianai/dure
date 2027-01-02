import { describe, expect, it } from "vitest";
import type { ChosenPlace, StartPlaceWhy } from "../../../cli/lib/contracts/start-place.mjs";
import { sentences, t } from "@/lib/i18n";
import { timeUntil } from "@/lib/ui/moment";
import { startNote, startNoteReset, unknownPlace } from "./startPlaceNotice";

const cloud = "Codex Cloud";
const resetsAtMs = Date.now() + 2 * 86_400_000;
const note = (place: ChosenPlace, account?: string, expired = false) =>
	startNote({ placeNotice: { place, provider: "codex", account } }, false, expired)?.text;
const why = (reason: StartPlaceWhy) => note({ kind: "here", why: reason });
const here = (key: string, vars?: Record<string, string | number>) =>
	t("work.place.here", { why: t(key, vars) });

describe("the line about where Dure started an agent", () => {
	it("names the cloud, the account and its week, until that week has reset", () => {
		const place = { kind: "cloud", leftPercent: 82, resetsAtMs } as const;
		expect(note(place, "Work")).toBe(
			t("work.place.cloudWeek", { cloud, chosen: "Work", left: 82, time: timeUntil(resetsAtMs) }),
		);
		expect(startNoteReset({ placeNotice: { place, provider: "codex" } })).toBe(resetsAtMs);
		expect(note(place, "Work", true)).toBe(t("work.place.cloudAccount", { cloud, chosen: "Work" }));
		expect(note({ kind: "cloud", leftPercent: 82 }, "Work")).toBe(
			t("work.place.cloudLeft", { cloud, chosen: "Work", left: 82 }),
		);
		expect(note({ kind: "cloud" })).toBe(t("work.place.cloud", { cloud }));
	});

	it("names the repository whose choice sent it there", () => {
		const said = startNote({ placeNotice: { place: { kind: "cloud", setFor: "owner/name" }, provider: "codex", account: "Work" } }, false, false);
		expect(said?.text).toBe(sentences([
			t("work.place.cloudAccount", { cloud, chosen: "Work" }),
			t("work.place.setFor", { repository: "owner/name" }),
		]));
		expect(said?.whole).toEqual(["Work", "owner/name"]);
	});

	it("says what kept the task on this computer", () => {
		expect(why({ reason: "files" })).toBe(here("work.place.why.files", { cloud }));
		expect(why({ reason: "unpublished", files: 1, commits: 0 })).toBe(here("work.place.why.file"));
		expect(why({ reason: "unpublished", files: 3, commits: 0 })).toBe(here("work.place.why.changedFiles", { files: 3 }));
		expect(why({ reason: "unpublished", files: 0, commits: 2 })).toBe(here("work.place.why.commits", { commits: 2 }));
		expect(why({ reason: "unpublished", files: 1, commits: 2 })).toBe(here("work.place.why.filesAndCommits"));
		expect(why({ reason: "cloud_task_private", kind: "email", line: 3 })).toBe(here("work.place.why.email", { line: 3 }));
		expect(why({ reason: "cloud_task_private", kind: "project_rule", line: 5 })).toBe(here("work.place.why.project_rule", { line: 5 }));
		expect(why({ reason: "cloud_task_private", kind: "unknown", line: 3 })).toBe(t("work.place.hereOnly"));
		expect(why({ reason: "room" })).toBe(here("work.place.why.room", { cloud }));
		const picked = why({ reason: "picked", picked: ["model", "branch"] });
		expect(picked).toContain(t("work.place.pick.model"));
		expect(picked).toContain(t("work.place.pick.branch"));
		// A reason that a newer backend added still names the place.
		expect(why({ reason: "something_new" })).toBe(t("work.place.hereOnly"));
	});

	it("names the other account as the app does", () => {
		const place = { kind: "here", why: { reason: "account", id: "acc-1" } } as const;
		const text = startNote({ placeNotice: { place, provider: "codex", elsewhere: "Home" } }, false, false)?.text;
		expect(text).toBe(here("work.place.why.account", { account: "Home", cloud }));
	});

	it("adds the missing step to the same line", () => {
		expect(why({ reason: "setup", code: "cloud_sign_in" })).toBe(
			t("work.place.here", {
				why: sentences([
					t("work.place.why.setup", { cloud }),
					t("work.cloud.signIn", { name: cloud, provider: "Codex" }),
				]),
			}),
		);
	});

	it("says why the cloud refused a task that goes on here", () => {
		const refused = (code: string, elsewhere?: string) =>
			startNote({ placeNotice: { place: { kind: "here", why: { reason: "refused", code } }, provider: "codex", elsewhere } }, false, false)?.text;
		expect(why({ reason: "refused", code: "cloud_start_refused", detail: "Not today" }))
			.toContain(t("work.cloud.startRefusedWithMessage", { message: "Not today" }));
		expect(refused("cloud_task_limit", "Work")).toBe(here("work.cloud.taskLimit"));
		expect(refused("cloud_usage_limit", "Work")).toBe(here("work.place.why.refusedLimit", { cloud, account: "Work" }));
		expect(refused("cloud_usage_limit")).toBe(here("work.place.why.refusedLimitOwn", { cloud }));
		expect(refused("cloud_rate_limit", "Work")).toBe(here("work.place.why.refusedRate", { cloud, account: "Work" }));
		expect(refused("cloud_sign_in", "Work")).toBe(why({ reason: "setup", code: "cloud_sign_in" }));
		expect(refused("cloud_new_code")).toBe(here("work.place.why.refused", { cloud }));
	});

	it("says when nobody knows whether the cloud has the task", () => {
		expect(unknownPlace("codex", "cloud_turn_failed")).toBe(t("work.place.unanswered", { cloud }));
		expect(unknownPlace("codex", "agent_spawn_structured_prompt_failed")).toBe(t("work.place.unknown", { cloud }));
		expect(unknownPlace("codex", "cloud_task_limit")).toBe(
			sentences([t("work.cloud.taskLimit"), t("work.place.unknown", { cloud })]),
		);
		expect(unknownPlace("codex", "cloud_usage_limit")).toBe(
			sentences([t("agents.chat.turnFailure.usageLimit"), t("work.place.unknown", { cloud })]),
		);
		expect(unknownPlace("codex", "cloud_sign_in")).toBeUndefined();
	});

	it("joins the account that Dure took first for a task that stays here", () => {
		const text = startNote({
			placeNotice: { place: { kind: "here", why: { reason: "room" } }, provider: "codex", account: "Home" },
			accountNotice: { notice: { reason: "first", leftPercent: 60 }, selected: "Work", chosen: "Home" },
		}, false, false)?.text;
		expect(text).toBe(
			sentences([here("work.place.why.room", { cloud }), t("work.place.uses", { chosen: "Home", left: 60 })]),
		);
	});
});
