import { describe, expect, it } from "vitest";
import {
	describeLaunchAccount,
	launchAccountNote,
	launchAccountReset,
} from "./launchAccountNotice";
import { compactDuration, momentLabel } from "@/lib/ui/moment";
import { t } from "@/lib/i18n";

const accounts = [
	{ id: "work", name: "Work", dir: "/work", provider: "codex" },
	{ id: "home", name: "Home", dir: "/home", provider: "codex" },
] as const;
const resetsAtMs = 2_000_000_000_000;
const limit = { window: "weekly", scope: "Fable", resetsAtMs } as const;
const notice = { reason: "limit", limit } as const;

describe("the account in New's start confirmation", () => {
	it("names the exact limit, model, reset, and chosen account", () => {
		const account = describeLaunchAccount(
			notice,
			"work",
			"home",
			"codex",
			accounts,
		);
		const line = launchAccountNote(account, false, false).text;
		expect(line).toContain(
			t("work.new.modelLimited", {
				selected: "Work",
				limit: t("work.new.weeklyLimit"),
				scope: "Fable",
				reset: momentLabel(resetsAtMs, Date.now()),
			}),
		);
		expect(line).toContain(t("work.new.accountSwitched", { chosen: "Home" }));
	});

	it("names the provider default as an account in both parts of the note", () => {
		const account = describeLaunchAccount({ ...notice, alternative: "home" }, null, null, "codex", accounts);
		const note = launchAccountNote(account, false, false);
		expect(note.text).toContain(t("work.new.modelLimited", {
			selected: t("work.new.defaultAccountSubject"),
			limit: t("work.new.weeklyLimit"), scope: "Fable", reset: momentLabel(resetsAtMs, Date.now()),
		}));
		expect(note.text).toContain(t("work.new.accountAlternative", {
			chosen: t("work.new.defaultAccount"), alternative: "Home",
		}));
		expect(note.suggestion).toEqual({ from: null, id: "home", name: "Home" });
	});

	it("explains cloud ownership only for a named environment", () => {
		for (const environmentId of [undefined, "asenvcfg_qa"]) {
			const account = describeLaunchAccount(notice, "work", "work", "codex", accounts, undefined, {
				kind: "cloud", environmentId,
			});
			const note = launchAccountNote(account, false, false);
			expect(note.text).toContain(t(environmentId ? "work.new.accountCloudOwned" : "work.new.accountCloudUnverified", { chosen: "Work" }));
			expect(note.warning).toBe(t("work.new.accountFirstReply"));
			expect(note.suggestion).toBeUndefined();
		}
	});

	it("distinguishes a fixed pick with room elsewhere from one without", () => {
		for (const alternative of [undefined, "home"]) {
			const account = describeLaunchAccount(
				{ reason: "limit", limit: { window: "5h", resetsAtMs }, alternative },
				"work",
				"work",
				"codex",
				accounts,
			);
			const line = launchAccountNote(account, false, false).text;
			expect(line).toContain(t("work.new.fiveHourLimit"));
			expect(launchAccountNote(account, false, false).warning).toBe(
				alternative ? undefined : t("work.new.accountFirstReply"),
			);
			expect(launchAccountNote(account, true, false).warning).toBeUndefined();
			expect(launchAccountNote(account, false, true)).toEqual({
				text: t("work.new.accountSwitched", { chosen: "Work" }),
			});
			expect(launchAccountNote(account, false, false).suggestion).toEqual(
				alternative ? { from: "work", id: "home", name: "Home" } : undefined,
			);
			expect(line).toContain(
				alternative
					? t("work.new.accountAlternative", {
							chosen: "Work",
							alternative: "Home",
						})
					: t("work.new.accountKept", { chosen: "Work" }),
			);
		}
	});

	it("uses the remote picker’s names and IDs for registered aliases", () => {
		const account = describeLaunchAccount(
			{ ...notice, alternative: "alias" }, "codex-work", "codex-work", "codex", [],
			{
				profiles: ["codex-work", "codex-home", "alias"].map((referenceId, i) => ({
					schemaVersion: 1, providerId: "codex" as const, referenceId,
					credentialGeneration: i ? "two" : "one",
				})),
				policy: null, logins: null,
				names: new Map([["one", "Team"], ["two", "Home"]]),
			},
		);
		expect(account).toMatchObject({
			selected: "Team", chosen: "Team",
			suggestion: { from: "codex-work", id: "codex-home", name: "Home" },
		});
	});

	it("says how much the account used first has left and when its week ends", () => {
		const text = (resetsAtMs?: number) => {
			const account = describeLaunchAccount({ reason: "first", leftPercent: 43, resetsAtMs }, "work", "home", "codex", accounts);
			expect(launchAccountReset(account)).toBe(resetsAtMs);
			const note = launchAccountNote(account, false, false);
			expect(note.warning).toBeUndefined();
			expect(note.whole?.every((part) => note.text?.includes(part))).toBe(true);
			return note.text;
		};
		const inHours = (hours: number) => text(Date.now() + hours * 3_600_000 + 60_000);
		const week = (time: string) => t("work.new.accountFirstWeek", { chosen: "Home", left: 43, time });
		expect(text()).toBe(t("work.new.accountFirst", { chosen: "Home", left: 43 }));
		expect(inHours(21)).toBe(week(compactDuration([[21, "hour"]])));
		expect(inHours(47)).toBe(week(compactDuration([[47, "hour"]])));
		expect(inHours(50)).toBe(week(compactDuration([[2, "day"]])));
		expect(inHours(0)).toBe(week(compactDuration([[1, "hour"]])));
	});

	it("uses distinct IDs when names coincide and describes a replay without guessing a limit", () => {
		const same = accounts.map((entry) => ({ ...entry, name: "Personal" }));
		const account = describeLaunchAccount(
			{ reason: "planned" },
			"work",
			"home",
			"codex",
			same,
		);
		expect(account).toMatchObject({ selected: "work", chosen: "home" });
		expect(launchAccountNote(account, false, false).text).toBe(
			t("work.new.accountReplay", { chosen: "home" }),
		);
	});
});
