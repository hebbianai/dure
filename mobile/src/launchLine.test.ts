import type { TimelineRow } from "@/lib/team/timelineRows";
import { beforeEach, describe, expect, it } from "vitest";
import { launchRow } from "./launchLine";
import type { LaunchNotice, PlaceNotice } from "./newAgent";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

const HOUR = 3_600_000;
const item = { kind: "message", message: { seq: 1 } } as unknown as TimelineRow;
const say = (place: PlaceNotice, notice?: LaunchNotice, providerId = "codex") => {
	const launch = { seq: 1, notice, place: { notice: place, providerId, computer: "Studio" } };
	return launchRow(item, launch, 0)?.draw().textContent;
};
const here = (why: PlaceNotice["why"]): PlaceNotice => ({ kind: "here", why });

describe("where Dure sent a task from the phone", () => {
	beforeEach(() => saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" }));

	it("names the cloud, its account and whose choice it was", () => {
		const cloud = { kind: "cloud", account: "Work", leftPercent: 62, setFor: "owner/name" };
		expect(say(cloud)).toBe("Dure chose Codex Cloud, account “Work”: 62% left this week. Set for owner/name.");
		expect(say({ ...cloud, resetsAtMs: 9 * HOUR })).toContain("62% left this week, resets in 9 hr. Set for");
		// Once the week has ended its numbers say nothing.
		expect(say({ ...cloud, resetsAtMs: 0 })).toBe("Dure chose Codex Cloud, account “Work”. Set for owner/name.");
		expect(say({ kind: "cloud" }, undefined, "claude")).toBe("Dure chose Claude Cloud.");
	});

	it("names the computer and why the task stayed there", () => {
		expect(say(here({ reason: "unpublished", files: 3, commits: 0 })))
			.toBe("Dure chose Studio: 3 changed files aren't pushed, so the cloud wouldn't see them.");
		expect(say(here({ reason: "cloud_task_private", kind: "email" })))
			.toBe("Dure chose Studio: the task has an email address, so it wasn't sent to the cloud.");
		expect(say(here({ reason: "cloud_task_private", kind: "project_rule" })))
			.toBe("Dure chose Studio: the task has something this project keeps private, so it wasn't sent to the cloud.");
		expect(say(here({ reason: "room" })))
			.toBe("Dure chose Studio: no account that can run this project in Codex Cloud has room.");
		expect(say(here({ reason: "setup", code: "cloud_sign_in" }))).toContain("Sign in to Codex with a ChatGPT account");
		expect(say(here({ reason: "of a newer computer" }))).toBe("Dure chose Studio.");
	});

	it("joins the account that Dure took there", () => {
		const notice = { reason: "first", name: "Home", leftPercent: 43 };
		expect(say(here({ reason: "branch", name: "main" }), notice))
			.toMatch(/^Dure chose Studio: the cloud starts from main,.* It uses the account “Home”: 43% left this week\.$/);
	});

	it("puts no particle on the computer's name in Korean", () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
		expect(say(here({ reason: "unpublished", files: 0, commits: 1 })))
			.toBe("Dure가 Studio에서 실행합니다. 커밋 1개가 푸시되지 않아 클라우드에서 볼 수 없습니다.");
		expect(say(here({ reason: "cloud_task_private", kind: "project_rule" })))
			.toBe("Dure가 Studio에서 실행합니다. 작업에 이 프로젝트에서 비공개로 정한 내용이 있어 클라우드로 보내지 않았습니다.");
	});
});
