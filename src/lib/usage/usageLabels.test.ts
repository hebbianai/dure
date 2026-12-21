import { afterAll, describe, expect, it } from "vitest";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { CodexPolledRateLimit, CodexUsageSnapshot } from "@/lib/ipc";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import type { AccountUsageMeter } from "./accountUsageMeter";
import {
	accountLimitLines,
	codexCreditsLabel,
	codexResetCreditsLabel,
	uncheckedUsageNote,
	withInlineReset,
} from "./usageLabels";

function snapshot(
	credits: CodexPolledRateLimit["credits"],
): CodexUsageSnapshot {
	return {
		credentialId: "a",
		capturedAt: 100,
		attemptedAt: 100,
		error: null,
		rateLimits: [
			{
				limitId: "codex",
				limitName: null,
				usedPercent: null,
				usedPercentWeekly: null,
				resetsAt: null,
				weeklyResetsAt: null,
				credits,
			},
		],
	};
}

describe("Codex credit labels", () => {
	it("keeps reset counts separate, including zero, unknown and stale readings", () => {
		const value = {
			...snapshot({ hasCredits: false, unlimited: false, balance: "0" }),
			rateLimitResetsAvailable: 3,
		};
		expect(codexResetCreditsLabel(value, 110)).toBe(
			t("usage.resetCredits.available", { count: "3" }),
		);
		const zero = { ...value, rateLimitResetsAvailable: 0 };
		expect(codexResetCreditsLabel(zero, 110)).toBe(
			t("usage.resetCredits.available", { count: "0" }),
		);
		for (const count of [undefined, null, -1, 1.5, Number.NaN, Infinity]) {
			expect(
				codexResetCreditsLabel(
					{ ...value, rateLimitResetsAvailable: count },
					110,
				),
			).toBe(t("usage.resetCredits.unavailable"));
		}
		expect(codexResetCreditsLabel({ ...value, capturedAt: null }, 110)).toBe(
			t("usage.resetCredits.unavailable"),
		);
		for (const stale of [value, { ...value, error: "failed" }]) {
			expect(codexResetCreditsLabel(stale, stale.error ? 110 : 2000)).toBe(
				t("usage.credits.lastKnown", {
					credits: t("usage.resetCredits.available", { count: "3" }),
				}),
			);
		}
	});
	it("retains zero and fractional balances without inferring a count from hasCredits", () => {
		for (const balance of ["0", "1250.5", "0.001"]) {
			expect(
				codexCreditsLabel(
					snapshot({ hasCredits: true, unlimited: false, balance }),
					110,
				),
			).toBe(
				t("usage.credits.remaining", {
					balance: Number(balance).toLocaleString(undefined, {
						maximumFractionDigits: 20,
					}),
				}),
			);
		}
		for (const balance of [
			null,
			"",
			" ",
			"NaN",
			"Infinity",
			"-1",
			"not a number",
		]) {
			expect(
				codexCreditsLabel(
					snapshot({ hasCredits: true, unlimited: false, balance }),
					110,
				),
			).toBe(t("usage.credits.unavailable"));
		}
	});
	it("says a used-up limit keeps running on workspace credits", () => {
		const funded = snapshot({
			hasCredits: true,
			unlimited: false,
			balance: "39425.507414",
		});
		const balance = (39425.507414).toLocaleString(undefined, {
			maximumFractionDigits: 20,
		});
		expect(codexCreditsLabel(funded, 110, true)).toBe(
			t("usage.credits.inUse", { balance }),
		);
		expect(
			codexCreditsLabel(
				snapshot({ hasCredits: true, unlimited: true, balance: null }),
				110,
				true,
			),
		).toBe(t("usage.credits.inUseUnlimited"));
		// With nothing left, the limit does stop the account.
		expect(
			codexCreditsLabel(
				snapshot({ hasCredits: false, unlimited: false, balance: "0" }),
				110,
				true,
			),
		).toBe(t("usage.credits.remaining", { balance: "0" }));
		expect(codexCreditsLabel(funded, 110, false)).toBe(
			t("usage.credits.remaining", { balance }),
		);
		expect(codexCreditsLabel(funded, 2000, true)).toBe(
			t("usage.credits.lastKnown", {
				credits: t("usage.credits.inUse", { balance }),
			}),
		);
	});
	it("distinguishes unlimited from an absent or model-scoped balance", () => {
		expect(
			codexCreditsLabel(
				snapshot({ hasCredits: true, unlimited: true, balance: null }),
				110,
			),
		).toBe(t("usage.credits.unlimited"));
		for (const value of [
			undefined,
			snapshot(null),
			snapshot(undefined),
			{ ...snapshot(null), capturedAt: null },
		]) {
			expect(codexCreditsLabel(value, 110)).toBe(
				t("usage.credits.unavailable"),
			);
		}
		const model = snapshot({
			hasCredits: true,
			unlimited: false,
			balance: "999",
		});
		model.rateLimits[0].limitId = "model-only";
		expect(codexCreditsLabel(model, 110)).toBe(t("usage.credits.unavailable"));
	});
	it("identifies failed or old observations as last known instead of current balances", () => {
		const value = snapshot({
			hasCredits: true,
			unlimited: false,
			balance: "12",
		});
		const label = t("usage.credits.remaining", { balance: "12" });
		expect(codexCreditsLabel(value, 2000)).toBe(
			t("usage.credits.lastKnown", { credits: label }),
		);
		expect(
			codexCreditsLabel({ ...value, attemptedAt: 110, error: "failed" }, 110),
		).toBe(t("usage.credits.lastKnown", { credits: label }));
	});
});

describe("a reset said after a line", () => {
	it("says the time until the reset in the reader's language", () => {
		// Each test leaves the language as it found it: the suites around this
		// one set theirs once, when the file is read.
		const shown = currentLang();
		try {
			setLang("ko");
			expect(withInlineReset("x", "1d 2h")).toBe(
				`x ${t("usage.reset.inlineDotted", { reset: "1일 2시간" })}`,
			);
			setLang("en");
			expect(withInlineReset("x", "1d 2h")).toBe(
				`x ${t("usage.reset.inlineDotted", { reset: "1 day 2 hr" })}`,
			);
		} finally {
			setLang(shown);
		}
	});

	it("leaves the line as it is with no reset", () => {
		expect(withInlineReset("x", null)).toBe("x");
	});
});

describe("account limit lines after a reset", () => {
	const lang = currentLang();
	setLang("en");
	afterAll(() => setLang(lang));
	const nowSec = 1_800_000_000;
	const at = (sec: number) => momentLabelIn("en", sec * 1000, nowSec * 1000);
	const meter = (over: Partial<AccountUsageMeter>): AccountUsageMeter => ({
		pct: null,
		window: null,
		resetLabel: null,
		separate: [],
		resetWindows: [],
		unchecked: null,
		...over,
	});

	it("says when each window reset, folding windows that reset together, never a share", () => {
		const sonnet = {
			limitId: "seven_day_sonnet",
			limitName: "Sonnet",
			pct: 30,
			window: "weekly" as const,
			resetLabel: "2d",
			weeklyPct: 30,
			weeklyResetLabel: "2d",
		};
		const reset = (
			id: string,
			general: boolean,
			name: string | null,
			window: "5h" | "weekly" | null,
			resetAt: number,
		) => ({ id, general, name, window, resetAt });
		// The weekly windows reset together; another window reset earlier.
		const together = meter({
			separate: [sonnet],
			resetWindows: [
				reset("seven_day", true, null, "weekly", nowSec - 3_600),
				reset("seven_day_fable_5_1", false, "Fable 5.1", "weekly", nowSec - 3_600),
				reset("seven_day_lantern", false, null, null, nowSec - 86_400),
			],
		});
		expect(accountLimitLines(together, "Another limit", nowSec, "en")).toEqual({
			generalReset: {
				id: "seven_day seven_day_fable_5_1",
				label: `Weekly limits reset ${at(nowSec - 3_600)}`,
				pct: null,
			},
			separate: [
				{ id: "seven_day_sonnet", label: "Weekly · Sonnet · resets in 2 days", pct: 30 },
				{ id: "seven_day_lantern", label: `Another limit · reset ${at(nowSec - 86_400)}`, pct: null },
			],
		});
		// Windows of different periods that reset together say "Limits".
		const mixed = meter({
			resetWindows: [
				reset("five_hour", true, null, "5h", nowSec - 60),
				reset("seven_day_lantern", false, null, null, nowSec - 60),
			],
		});
		expect(accountLimitLines(mixed, "Another limit", nowSec, "en").generalReset?.label).toBe(
			`Limits reset ${at(nowSec - 60)}`,
		);
		// A current window Dure does not know reads as another limit too.
		const unknown = meter({
			separate: [
				{
					...sonnet,
					limitId: "seven_day_lantern",
					limitName: null,
					window: null,
					weeklyPct: null,
					weeklyResetLabel: null,
				},
			],
		});
		expect(accountLimitLines(unknown, "Another limit", nowSec, "en").separate).toEqual([
			{ id: "seven_day_lantern", label: "Another limit · resets in 2 days", pct: 30 },
		]);
		// One window alone keeps its own name.
		const alone = meter({
			resetWindows: [reset("seven_day_fable_5_1", false, "Fable 5.1", "weekly", nowSec - 7_200)],
		});
		expect(accountLimitLines(alone, "Another limit", nowSec, "en")).toEqual({
			generalReset: null,
			separate: [
				{ id: "seven_day_fable_5_1", label: `Weekly · Fable 5.1 · reset ${at(nowSec - 7_200)}`, pct: null },
			],
		});
		const fiveHour = meter({
			resetWindows: [reset("five_hour", true, null, "5h", nowSec - 60)],
		});
		expect(accountLimitLines(fiveHour, "Another limit", nowSec, "en").generalReset?.label).toBe(
			`5-hour limit · reset ${at(nowSec - 60)}`,
		);
	});

	it("says since when an account's usage was not checked, and what renews it", () => {
		const hint =
			"While Dure is open, it tries every few hours to have Claude Code renew this login. Using the account on this computer renews it at once.";
		expect(uncheckedUsageNote({ since: nowSec - 3 * 86_400 }, nowSec, "en")).toEqual({
			label: `Not checked since ${at(nowSec - 3 * 86_400)}`,
			hint,
		});
		expect(uncheckedUsageNote({ since: null }, nowSec, "en")).toEqual({
			label: "Not checked yet",
			hint,
		});
	});
});
