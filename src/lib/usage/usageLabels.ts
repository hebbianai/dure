import { currentLang, type Lang, t } from "@/lib/i18n";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { rawDurationIn, rawDurationPartsIn } from "@/lib/ui/compactDuration";
import type { AccountUsageMeter } from "@/lib/usage/accountUsageMeter";
import {
	type AccountUsageCheck,
	accountCheckFreshness,
	type ResetWindow,
	type UncheckedUsage,
} from "@/lib/usage/accountUsageSnapshots";
import type { LoginCredits } from "@/lib/usage/registeredLoginUsage";
import {
	type SignedOutDetail,
	formatLoginExpiry,
	formatLoginExpiryDay,
	formatSignedOutDetail,
} from "@/lib/usage/signedOutDetail";
import {
	type NamedLimitMeter,
	separateLimitReading,
} from "@/lib/usage/usageMeter";
import type { Provider } from "@/types";

/** The usage resets the account's check last read (`available`). */
export function codexResetCreditsLabel(
	check: AccountUsageCheck | undefined,
	available: number | null,
	nowSec: number,
): string {
	const count = check?.capturedAt ? available : null;
	if (count == null) return t("usage.resetCredits.unavailable");
	const label = t("usage.resetCredits.available", {
		count: count.toLocaleString(),
	});
	return accountCheckFreshness(check, nowSec) === "stale"
		? t("usage.credits.lastKnown", { credits: label })
		: label;
}

/** The account's workspace credit balance, as its account usage check last
 * read it (`credits`). `limitReached` says its plan limit is used up: with
 * a balance left, Codex keeps running on the credits, so the label says so
 * instead of leaving a bare 100% that reads as blocked. */
export function codexCreditsLabel(
	check: AccountUsageCheck | undefined,
	credits: LoginCredits | null,
	nowSec: number,
	limitReached = false,
): string {
	const balance = credits?.balance ?? Number.NaN;
	const shown = Number.isFinite(balance)
		? balance.toLocaleString(undefined, { maximumFractionDigits: 20 })
		: "";
	const label = credits?.unlimited
		? t(
				limitReached
					? "usage.credits.inUseUnlimited"
					: "usage.credits.unlimited",
			)
		: Number.isFinite(balance) && balance >= 0
			? t(
					limitReached && balance > 0
						? "usage.credits.inUse"
						: "usage.credits.remaining",
					{ balance: shown },
				)
			: null;
	if (!label) return t("usage.credits.unavailable");
	return accountCheckFreshness(check, nowSec) === "stale"
		? t("usage.credits.lastKnown", { credits: label })
		: label;
}

/** A raw duration (`1d 2h`) in the reader's language. */
export function usageDurationLabel(value: string | null): string | null {
	return value ? rawDurationIn(currentLang(), value) : null;
}

export function usageDurationParts(value: string | null): string[] {
	return value ? rawDurationPartsIn(currentLang(), value) : [];
}

export function usageResetLabel(value: string | null): string | null {
	return value ? t("usage.reset.standalone", { reset: value }) : null;
}

/** When a limit resets, for a glance (`in 23 hr`): only the largest unit of
 * the raw duration (`23h 27m`), so minutes show only under one hour. */
export function usageResetsInLabel(value: string | null): string | null {
	const [largest] = usageDurationParts(value);
	return largest ? t("usage.reset.in", { reset: largest }) : null;
}

/** How a list shows a separate limit (a model's own budget): its weekly
 * window when the provider reports one, else the window that binds, under
 * the period and the provider's name for it. `resetLabel` is the raw
 * duration (`1d 2h`) for the caller's own sentence. */
export interface SeparateLimitView {
	window: NamedLimitMeter["window"];
	id: string;
	name: string;
	label: string;
	pct: number;
	resetLabel: string | null;
}

export function usageWindowLabel(window: NamedLimitMeter["window"]): string | null {
	if (window === "weekly") return t("usage.window.weekly");
	if (window === "5h") return t("usage.window.fiveHour");
	return null;
}

/** A separate limit under its period, when the provider names one. */
function separateLimitLabel(
	window: NamedLimitMeter["window"],
	name: string,
): string {
	const period = usageWindowLabel(window);
	return period ? `${period} · ${name}` : name;
}

export function separateLimitView(
	meter: NamedLimitMeter,
	fallbackName: string,
): SeparateLimitView {
	const reading = separateLimitReading(meter);
	const name = reading.limitName ?? fallbackName;
	return {
		id: reading.limitId,
		window: reading.window,
		name,
		label: separateLimitLabel(reading.window, name),
		pct: reading.pct,
		resetLabel: reading.resetLabel,
	};
}

/** One line of an account's usage: what a window is and when it resets or
 * reset, and its share used, null once it reset with no reading since. */
export interface AccountLimitLine {
	id: string;
	label: string;
	pct: number | null;
	/** Times and number-unit pairs that can wrap only as a whole. */
	whole: readonly string[];
}

/** Separate limits as one-line phrases for an account row: what each limit
 * is and when it resets (`Weekly · Fable 5.1 · resets in 1d 2h`), beside its
 * use. */
function separateLimitPhrases(
	meters: readonly NamedLimitMeter[],
	fallbackName: string,
): AccountLimitLine[] {
	return meters.map((meter) => {
		const view = separateLimitView(meter, fallbackName);
		const parts = usageDurationParts(view.resetLabel);
		const reset = parts.join(" ");
		return {
			id: view.id,
			label: reset
				? `${view.label} · ${t("usage.reset.inlineShort", { reset })}`
				: view.label,
			pct: view.pct,
			whole: view.window === "5h"
				? [t("usage.window.fiveHour"), ...parts]
				: parts,
		};
	});
}

/** A window that reset since the account's last reading: what it is,
 * under the words its limit row uses, and when it reset. It never carries a
 * share used: another device may have used the account since. */
export function resetWindowView(
	reset: ResetWindow,
	nowSec: number,
	language: Lang,
	fallbackName = t("usage.limit.another"),
): { label: string; time: string } {
	return {
		label: reset.general
			? reset.window === "5h"
				? t("usage.limit.fiveHour")
				: t("usage.window.weeklyAllModels")
			: separateLimitLabel(reset.window, reset.name ?? fallbackName),
		time: momentLabelIn(language, reset.resetAt * 1000, nowSec * 1000),
	};
}

/** A reset window as one phrase (`Weekly · Fable 5.1 · reset Sat 9:00 AM`). */
function resetLine(
	reset: ResetWindow,
	nowSec: number,
	language: Lang,
	fallbackName?: string,
): AccountLimitLine {
	const { label, time } = resetWindowView(
		reset,
		nowSec,
		language,
		fallbackName,
	);
	return {
		id: reset.id,
		label: `${label} · ${t("usage.reset.passed", { time })}`,
		whole: reset.window === "5h" ? [reset.general ? label : t("usage.window.fiveHour"), time] : [time],
		pct: null,
	};
}

/** The reset windows as row lines, each with whether it holds the general
 * window. Windows that reset at one moment fold into one line ("Weekly
 * limits reset 4:11 PM"): one line each would repeat the same time. */
function resetLines(
	resets: readonly ResetWindow[],
	nowSec: number,
	language: Lang,
	fallbackName: string,
): { line: AccountLimitLine; general: boolean }[] {
	const moments = new Map<number, ResetWindow[]>();
	for (const reset of resets) {
		moments.set(reset.resetAt, [...(moments.get(reset.resetAt) ?? []), reset]);
	}
	return [...moments].map(([resetAt, together]) => {
		const general = together.some((reset) => reset.general);
		const [only, ...more] = together;
		if (only && more.length === 0)
			return { line: resetLine(only, nowSec, language, fallbackName), general };
		const time = momentLabelIn(language, resetAt * 1000, nowSec * 1000);
		const weekly = together.every((reset) => reset.window === "weekly");
		const key = weekly ? "usage.reset.weeklyLimitsAt" : "usage.reset.limitsAt";
		return {
			line: {
				id: together.map((reset) => reset.id).join(" "),
				label: t(key, { time }),
				whole: [time],
				pct: null,
			},
			general,
		};
	});
}

/** An account meter's lines beside its general reading: `generalReset` is
 * the line for a general window that reset with no current reading left,
 * which a row shows in its general line's place, and `separate` the
 * separate limits in use, then the other resets. */
export function accountLimitLines(
	meter: AccountUsageMeter,
	fallbackName: string,
	nowSec: number,
	language: Lang,
): { generalReset: AccountLimitLine | null; separate: AccountLimitLine[] } {
	const resets = resetLines(meter.resetWindows, nowSec, language, fallbackName);
	return {
		generalReset: resets.find((reset) => reset.general)?.line ?? null,
		separate: [
			...separateLimitPhrases(meter.separate, fallbackName),
			...resets.filter((reset) => !reset.general).map(({ line }) => line),
		],
	};
}

/** Why an account's usage is not current, in one short line, and what
 * renews it, which a list says once (as the line's tooltip). */
export function uncheckedUsageNote(
	unchecked: UncheckedUsage,
	nowSec: number,
	language: Lang,
): { label: string; hint: string; time?: string } {
	const time = unchecked.since == null
		? undefined
		: momentLabelIn(language, unchecked.since * 1000, nowSec * 1000);
	return {
		time,
		label: time ? t("usage.account.notCheckedSince", { time }) : t("usage.account.notCheckedYet"),
		hint: t("usage.account.notCheckedHint"),
	};
}

/** One signed-out account's status line in the current desktop locale, e.g.
 * "Signed out since 10:41 PM. Claude refused the sign-in." */
export function accountSignedOutText(
	detail: SignedOutDetail | null | undefined,
	provider: Provider,
	nowMs?: number,
): string {
	return formatSignedOutDetail(detail, {
		provider,
		locale: currentLang(),
		nowMs,
		translate: t,
	});
}

/** One expiring account's status line in the current desktop locale once within
 * a week, e.g. "Sign-in ends January 3", else null. */
export function accountSignInExpiryText(
	expiresAtMs: number | null | undefined,
	nowMs?: number,
): string | null {
	return formatLoginExpiry(expiresAtMs, {
		locale: currentLang(),
		nowMs,
		translate: t,
	});
}

/** Just the day an expiring account ends in the current desktop locale
 * ("today", "tomorrow", or "December 31") for bundled rows, else null. */
export function accountSignInExpiryDay(
	expiresAtMs: number | null | undefined,
	nowMs?: number,
): { readonly label: string; readonly isToday: boolean } | null {
	return formatLoginExpiryDay(expiresAtMs, {
		locale: currentLang(),
		nowMs,
		translate: t,
	});
}
