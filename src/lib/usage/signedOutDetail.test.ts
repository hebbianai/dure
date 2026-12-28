import { describe, expect, it } from "vitest";
import { dayLabelIn } from "@/lib/ui/clockMoment";
import {
	SIGN_IN_EXPIRES_SOON_MS,
	formatLoginExpiry,
	formatSignedOutDetail,
	isLoginExpiringSoon,
	mergeSignedOutDetails,
	parseLoginExpiresAtMs,
	parseSignedOutDetail,
	signedOutFromCheckError,
} from "./signedOutDetail";

const EN: Record<string, string> = {
	"agents.status.signedOut": "Signed out",
	"agents.status.signedOutSince": "Signed out since {time}.",
	"agents.status.signedOutSinceDetail": "Signed out since {time}. {detail}",
	"agents.status.signedOutDetail": "Signed out. {detail}",
	"agents.status.signedOut.loginRefused": "{provider} refused the sign-in.",
	"agents.status.signedOut.loginExpired": "The sign-in expired.",
	"agents.status.signedOut.notSignedIn":
		"{provider} says it isn't signed in.",
	"agents.status.signedOut.noStoredLogin": "No sign-in is stored for it.",
	"agents.status.signedOut.providerFallback": "The provider",
	"agents.status.signInEnds": "Sign-in ends {date}",
	"agents.status.signInEndsToday": "Sign-in ends today",
	"agents.status.signInEndsTomorrow": "Sign-in ends tomorrow",
};

function translate(key: string, vars?: Record<string, string>): string {
	let text = EN[key] ?? key;
	if (vars) {
		for (const [name, value] of Object.entries(vars)) {
			text = text.split(`{${name}}`).join(value);
		}
	}
	return text;
}

describe("signedOutDetail", () => {
	it("parses camelCase and snake_case wire shapes and ignores unknown observations", () => {
		expect(
			parseSignedOutDetail({
				sinceMs: 1_700_000_000_000,
				lastSeen: "login_refused",
			}),
		).toEqual({ sinceMs: 1_700_000_000_000, lastSeen: "login_refused" });
		expect(
			parseSignedOutDetail({
				since_ms: 1_700_000_000_000,
				last_seen: "login_expired",
			}),
		).toEqual({ sinceMs: 1_700_000_000_000, lastSeen: "login_expired" });
		expect(
			parseSignedOutDetail({ sinceMs: 1_700_000_000_000, lastSeen: "future_v9" }),
		).toEqual({ sinceMs: 1_700_000_000_000, lastSeen: null });
		expect(parseSignedOutDetail({ lastSeen: "future_v9" })).toBeNull();
		expect(parseSignedOutDetail(null)).toBeNull();
	});

	it("merges earliest timestamp and highest-priority observation", () => {
		expect(
			mergeSignedOutDetails(
				{ sinceMs: 2_000, lastSeen: "no_stored_login" },
				{ sinceMs: 1_000, lastSeen: "login_refused" },
				{ sinceMs: 3_000, lastSeen: "not_signed_in" },
			),
		).toEqual({ sinceMs: 1_000, lastSeen: "login_refused" });
	});

	it("maps signed-out check errors and excludes routine Claude access-token expiry", () => {
		expect(
			signedOutFromCheckError("claude_usage_login_rejected", 5_000),
		).toEqual({ sinceMs: 5_000, lastSeen: "login_refused" });
		expect(signedOutFromCheckError("codex_usage_login_expired", 5_000)).toEqual(
			{ sinceMs: 5_000, lastSeen: "login_expired" },
		);
		expect(
			signedOutFromCheckError("claude_usage_not_signed_in", 5_000),
		).toEqual({ sinceMs: 5_000, lastSeen: "no_stored_login" });
		expect(
			signedOutFromCheckError("grok_usage_not_signed_in", 5_000),
		).toEqual({ sinceMs: 5_000, lastSeen: "not_signed_in" });
		expect(
			signedOutFromCheckError("claude_usage_login_expired", 5_000),
		).toBeNull();
		expect(signedOutFromCheckError("claude_usage_rate_limited", 5_000)).toBeNull();
	});

	it("formats same-day sign-out with timestamp and provider refusal", () => {
		const since = new Date(2026, 11, 28, 22, 41, 0).getTime();
		const now = new Date(2026, 11, 28, 23, 5, 0).getTime();
		expect(
			formatSignedOutDetail(
				{ sinceMs: since, lastSeen: "login_refused" },
				{ provider: "claude", locale: "en-US", nowMs: now, translate },
			),
		).toBe("Signed out since 10:41 PM. Claude Code refused the sign-in.");
	});

	it("includes date when signed out on an earlier day", () => {
		const since = new Date(2026, 11, 27, 22, 41, 0).getTime();
		const now = new Date(2026, 11, 28, 9, 0, 0).getTime();
		expect(
			formatSignedOutDetail(
				{ sinceMs: since, lastSeen: "login_expired" },
				{ provider: "codex", locale: "en-US", nowMs: now, translate },
			),
		).toBe("Signed out since Dec 27, 10:41 PM. The sign-in expired.");
	});

	it("degrades cleanly when only timestamp, only observation, or neither is known", () => {
		const since = new Date(2026, 11, 28, 22, 41, 0).getTime();
		const now = new Date(2026, 11, 28, 23, 0, 0).getTime();
		expect(
			formatSignedOutDetail(
				{ sinceMs: since, lastSeen: null },
				{ provider: "claude", locale: "en-US", nowMs: now, translate },
			),
		).toBe("Signed out since 10:41 PM.");
		expect(
			formatSignedOutDetail(
				{ sinceMs: null, lastSeen: "no_stored_login" },
				{ provider: "claude", locale: "en-US", nowMs: now, translate },
			),
		).toBe("Signed out. No sign-in is stored for it.");
		expect(
			formatSignedOutDetail(
				{ sinceMs: null, lastSeen: "not_signed_in" },
				{ provider: undefined, locale: "en-US", nowMs: now, translate },
			),
		).toBe("Signed out. The provider says it isn't signed in.");
		expect(
			formatSignedOutDetail(null, {
				provider: "claude",
				locale: "en-US",
				nowMs: now,
				translate,
			}),
		).toBe("Signed out");
	});

	it("formats sign-in expiry only when ahead and within seven days, using today and tomorrow in words", () => {
		const now = new Date(2026, 11, 28, 9, 0, 0).getTime();
		const laterToday = new Date(2026, 11, 28, 18, 0, 0).getTime();
		const tomorrow = new Date(2026, 11, 29, 15, 0, 0).getTime();
		const jan3 = new Date(2027, 0, 3, 15, 0, 0).getTime();
		expect(parseLoginExpiresAtMs(jan3)).toBe(jan3);
		expect(parseLoginExpiresAtMs(0)).toBeNull();
		expect(parseLoginExpiresAtMs("2027-01-03")).toBeNull();
		expect(isLoginExpiringSoon(jan3, now)).toBe(true);
		expect(isLoginExpiringSoon(now + SIGN_IN_EXPIRES_SOON_MS, now)).toBe(true);
		expect(isLoginExpiringSoon(now + SIGN_IN_EXPIRES_SOON_MS + 1, now)).toBe(false);
		expect(isLoginExpiringSoon(now, now)).toBe(false);
		expect(isLoginExpiringSoon(now - 1_000, now)).toBe(false);
		expect(
			formatLoginExpiry(laterToday, { locale: "en-US", nowMs: now, translate }),
		).toBe("Sign-in ends today");
		expect(
			formatLoginExpiry(tomorrow, { locale: "en-US", nowMs: now, translate }),
		).toBe("Sign-in ends tomorrow");
		expect(
			dayLabelIn("en-US", tomorrow, now, {
				today: "Today",
				yesterday: "Yesterday",
				tomorrow: "Tomorrow",
			}),
		).toBe("Tomorrow");
		expect(
			formatLoginExpiry(jan3, { locale: "en-US", nowMs: now, translate }),
		).toBe("Sign-in ends January 3");
		expect(
			formatLoginExpiry(now + SIGN_IN_EXPIRES_SOON_MS + 1, {
				locale: "en-US",
				nowMs: now,
				translate,
			}),
		).toBeNull();
		expect(
			formatLoginExpiry(null, { locale: "en-US", nowMs: now, translate }),
		).toBeNull();
	});
});
