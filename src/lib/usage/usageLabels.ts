import { type Lang, t } from "@/lib/i18n";
import type { CodexUsageSnapshot } from "@/lib/ipc";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import type { AccountUsageMeter } from "@/lib/usage/accountUsageMeter";
import {
	accountSnapshotFreshness,
	type ResetWindow,
	type UncheckedUsage,
} from "@/lib/usage/accountUsageSnapshots";
import {
	type NamedLimitMeter,
	separateLimitReading,
} from "@/lib/usage/usageMeter";

export function codexResetCreditsLabel(
	snapshot: CodexUsageSnapshot | undefined,
	nowSec: number,
): string {
	const count = snapshot?.capturedAt ? snapshot.rateLimitResetsAvailable : null;
	if (count == null || !Number.isSafeInteger(count) || count < 0) {
		return t("usage.resetCredits.unavailable");
	}
	const label = t("usage.resetCredits.available", {
		count: count.toLocaleString(),
	});
	return accountSnapshotFreshness(snapshot, nowSec) === "stale"
		? t("usage.credits.lastKnown", { credits: label })
		: label;
}

/** The account's workspace credit balance. `limitReached` says its plan
 * limit is used up: with a balance left, Codex keeps running on the credits,
 * so the label says so instead of leaving a bare 100% that reads as blocked. */
export function codexCreditsLabel(
	snapshot: CodexUsageSnapshot | undefined,
	nowSec: number,
	limitReached = false,
): string {
	const credits = snapshot?.capturedAt
		? snapshot.rateLimits.find((limit) => limit.limitId === "codex")?.credits
		: null;
	const raw = credits?.balance?.trim();
	const balance = raw ? Number(raw) : Number.NaN;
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
	return accountSnapshotFreshness(snapshot, nowSec) === "stale"
		? t("usage.credits.lastKnown", { credits: label })
		: label;
}

export function usageDurationLabel(value: string | null): string | null {
	return (
		value
			?.replace(/(\d+)d/g, (_, n: string) => t("usage.duration.days", { n }))
			.replace(/(\d+)h/g, (_, n: string) => t("usage.duration.hours", { n }))
			.replace(/(\d+)m/g, (_, n: string) =>
				t("usage.duration.minutes", { n }),
			) ?? null
	);
}

export function usageResetLabel(value: string | null): string | null {
	return value ? t("usage.reset.standalone", { reset: value }) : null;
}

/** How a list shows a separate limit (a model's own budget): its weekly
 * window when the provider reports one, else the window that binds, under
 * the period and the provider's name for it. `resetLabel` is the raw
 * duration (`1d 2h`) for the caller's own sentence. */
export interface SeparateLimitView {
	id: string;
	label: string;
	pct: number;
	resetLabel: string | null;
}

/** A separate limit under its period, when the provider names one. */
function separateLimitLabel(
	window: "5h" | "weekly" | null,
	name: string,
): string {
	const period =
		window === "weekly"
			? t("usage.window.weekly")
			: window === "5h"
				? t("usage.window.fiveHour")
				: null;
	return period ? `${period} · ${name}` : name;
}

export function separateLimitView(
	meter: NamedLimitMeter,
	fallbackName: string,
): SeparateLimitView {
	const reading = separateLimitReading(meter);
	return {
		id: reading.limitId,
		label: separateLimitLabel(
			reading.window,
			reading.limitName ?? fallbackName,
		),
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
		const reset = usageDurationLabel(view.resetLabel);
		return {
			id: view.id,
			label: reset
				? `${view.label} · ${t("usage.reset.inlineShort", { reset })}`
				: view.label,
			pct: view.pct,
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
	fallbackName = t("usage.limit.separateModel"),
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
		pct: null,
	};
}

/** An account meter's separate limits as row lines: those in use, then
 * those that reset since the last reading. */
export function accountSeparateLines(
	meter: AccountUsageMeter,
	fallbackName: string,
	nowSec: number,
	language: Lang,
): AccountLimitLine[] {
	return [
		...separateLimitPhrases(meter.separate, fallbackName),
		...meter.resetWindows
			.filter((reset) => !reset.general)
			.map((reset) => resetLine(reset, nowSec, language, fallbackName)),
	];
}

/** The general window that reset since the account's last reading as a
 * line; null while a current general reading is left. */
export function accountGeneralResetLine(
	meter: AccountUsageMeter,
	nowSec: number,
	language: Lang,
): AccountLimitLine | null {
	const reset = meter.resetWindows.find((window) => window.general);
	return reset ? resetLine(reset, nowSec, language) : null;
}

/** Why an account's usage is not current: the check reads it again only
 * once the account is next used. */
export function uncheckedUsageLabel(
	unchecked: UncheckedUsage,
	nowSec: number,
	language: Lang,
): string {
	return unchecked.since == null
		? t("usage.account.notCheckedYet")
		: t("usage.account.notCheckedSince", {
				time: momentLabelIn(language, unchecked.since * 1000, nowSec * 1000),
			});
}

/** Tooltip lines for separate limits: each window the provider reports,
 * with its reset. */
export function separateLimitTipLines(
	meters: readonly NamedLimitMeter[],
	fallbackName: string,
): string[] {
	const withReset = (line: string, reset: string | null) =>
		reset ? `${line} ${t("usage.reset.inlineDotted", { reset })}` : line;
	return meters.flatMap((meter) => {
		const model = meter.limitName ?? fallbackName;
		const pct = Math.round(meter.pct ?? 0);
		const primary =
			meter.window === "weekly"
				? t("usage.limit.tipModelWeeklyPct", { model, pct })
				: meter.window === "5h"
					? t("usage.limit.tipModelFiveHourPct", { model, pct })
					: t("usage.limit.tipNamedPct", { model, pct });
		const lines = [withReset(primary, meter.resetLabel)];
		if (meter.window === "5h" && meter.weeklyPct != null) {
			lines.push(
				withReset(
					t("usage.limit.tipModelWeeklyPct", {
						model,
						pct: Math.round(meter.weeklyPct),
					}),
					meter.weeklyResetLabel,
				),
			);
		}
		return lines;
	});
}
