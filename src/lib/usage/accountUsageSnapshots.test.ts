import { describe, expect, it } from "vitest";
import { servedLogin } from "@/test/loginUsageFixture";
import {
	accountCheckFreshness,
	accountLoginUsage,
	accountUsageCheck,
	providerLastCheckAt,
	type ResetWindow,
	shownResetWindows,
	uncheckedUsage,
} from "./accountUsageSnapshots";

describe("accountUsageSnapshots", () => {
	it("finds a provider's newest check among its accounts, and none before any", () => {
		const checked = (id: string | null, checkedAt: number | null) =>
			servedLogin(id, {
				capturedAt: 50,
				source: "check",
				lastCheck: checkedAt === null ? null : { checkedAt, error: null },
			});
		const usage = {
			input: 0,
			output: 0,
			cacheRead: 0,
			cacheWrite: 0,
			total: 0,
			usedPercent: null,
			usedPercentWeekly: null,
			resetsAt: null,
			weeklyResetsAt: null,
			rateLimits: [],
		};
		const report = {
			claude: usage,
			codex: usage,
			codexAccounts: [],
			claudeLogins: [checked("a", 100), checked("b", 300), checked(null, null)],
			codexLogins: [checked("c", 900)],
		};
		expect(providerLastCheckAt(report, "claude")).toBe(300);
		expect(providerLastCheckAt(report, "codex")).toBe(900);
		expect(providerLastCheckAt(report, "antigravity")).toBeNull();
		expect(
			providerLastCheckAt({ ...report, claudeLogins: [checked("a", null)] }, "claude"),
		).toBeNull();
	});

	it("calls a check that failed since its last success stale, and an old one too", () => {
		const check = { capturedAt: 100, attemptedAt: 100, error: null };
		expect(accountCheckFreshness(check, 110)).toBe("fresh");
		expect(
			accountCheckFreshness(
				{ ...check, attemptedAt: 200, error: "codex_usage_unavailable" },
				210,
			),
		).toBe("stale");
		expect(accountCheckFreshness(check, 100 + 31 * 60)).toBe("stale");
		expect(accountCheckFreshness({ ...check, capturedAt: null }, 110)).toBe(
			"unavailable",
		);
		expect(accountCheckFreshness(undefined, 110)).toBe("unavailable");
	});

	it("reads an account's check from its login: its reading only when the limits are the check's", () => {
		const login = (
			source: "check" | "statusLine" | null,
			lastCheck: { checkedAt: number; error: string | null } | null,
		) =>
			accountLoginUsage(
				[servedLogin("acc", { capturedAt: 100, source, lastCheck })],
				"acc",
			);
		expect(
			accountUsageCheck(login("check", { checkedAt: 200, error: "codex_usage_timeout" })),
		).toEqual({ capturedAt: 100, attemptedAt: 200, error: "codex_usage_timeout" });
		// A newer statusLine reading: the check's own reading is not shown.
		expect(
			accountUsageCheck(login("statusLine", { checkedAt: 90, error: null })),
		).toEqual({ capturedAt: null, attemptedAt: 90, error: null });
		expect(accountUsageCheck(login("check", null))).toEqual({
			capturedAt: 100,
			attemptedAt: null,
			error: null,
		});
		// The check never tried it, or a backend that does not say.
		expect(accountUsageCheck(login(null, null))).toBeUndefined();
		expect(accountUsageCheck(null)).toBeUndefined();
	});

	it("finds an account's limits by its credential, the default login by none, and parses them", () => {
		const logins = [
			servedLogin("acc-work", {
				capturedAt: 100,
				fiveHour: { usedPercent: 40, resetsAt: 2_000 },
			}),
			servedLogin(null, { capturedAt: 90 }),
			{ credentialId: "acc-unread", usage: null },
		];
		expect(accountLoginUsage(logins, "acc-work")?.fiveHour).toEqual({
			usedPercent: 40,
			capturedAtMs: 100_000,
			resetsAtMs: 2_000_000,
		});
		expect(accountLoginUsage(logins, undefined)?.capturedAtMs).toBe(90_000);
		// Nothing read, an account the report does not list, or no report.
		expect(accountLoginUsage(logins, "acc-unread")).toBeNull();
		expect(accountLoginUsage(logins, "acc-missing")).toBeNull();
		expect(accountLoginUsage(undefined, "acc-work")).toBeNull();
	});

	it("lists a general reset only while that window has no current reading, the weekly alone once both reset", () => {
		const reset = (id: string, general: boolean, window: ResetWindow["window"]): ResetWindow => ({
			id,
			general,
			name: general ? null : id,
			window,
			resetAt: 1,
		});
		const fiveHour = reset("five_hour", true, "5h");
		const weekly = reset("seven_day", true, "weekly");
		const fable = reset("seven_day_fable", false, "weekly");
		const ids = (current: { fiveHour: boolean; weekly: boolean }) =>
			shownResetWindows([fiveHour, weekly, fable], current).map(({ id }) => id);
		expect(ids({ fiveHour: false, weekly: false })).toEqual(["seven_day", "seven_day_fable"]);
		expect(ids({ fiveHour: false, weekly: true })).toEqual(["five_hour", "seven_day_fable"]);
		expect(ids({ fiveHour: true, weekly: false })).toEqual(["seven_day", "seven_day_fable"]);
		expect(ids({ fiveHour: true, weekly: true })).toEqual(["seven_day_fable"]);
		expect(
			shownResetWindows([fiveHour], { fiveHour: false, weekly: false }).map(({ id }) => id),
		).toEqual(["five_hour"]);
	});

	it("waits for the account's next use only while its login has expired and nothing read it since", () => {
		const check = (error: string | null) => ({
			capturedAt: 10,
			attemptedAt: 100,
			error,
		});
		expect(uncheckedUsage(check("claude_usage_login_expired"), 10)).toEqual({ since: 10 });
		expect(uncheckedUsage(check("claude_usage_login_expired"), null)).toEqual({ since: null });
		// A reading after the failed attempt: the account was used since.
		expect(uncheckedUsage(check("claude_usage_login_expired"), 101)).toBeNull();
		// Other failures are retried on the check's own schedule.
		expect(uncheckedUsage(check("claude_usage_rate_limited"), 10)).toBeNull();
		expect(uncheckedUsage(check(null), 10)).toBeNull();
		expect(uncheckedUsage(undefined, 10)).toBeNull();
	});
});
