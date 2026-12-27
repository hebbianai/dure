import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import type { UsageRecentReport } from "@/lib/ipc";
import { currentLang, t } from "@/lib/i18n";
import { accountLoginUsage, SERVED_LOGINS, USAGE_OBSERVATION_FRESH_FOR_SECONDS } from "@/lib/usage/accountUsageSnapshots";
import { isCheckedProvider, readsDefaultLogin } from "@/lib/usage/accountUsageProfiles";
import {
	providerAccountMeter,
	registeredLoginMeter,
	loginGeneralLimits,
	providerAccountWeeklyUse,
} from "@/lib/usage/accountUsageMeter";
import {
	accountLimitLines,
	separateLimitView,
	uncheckedUsageNote,
	usageDurationLabel,
	usageWindowLabel,
} from "@/lib/usage/usageLabels";
import { fmtAgo, fmtReset, limitReached } from "@/lib/usage/usageMeter";
import { weekdayResetLabel } from "@/lib/usage/providerUsageView";
import type { Provider } from "@/types";

/** The two general windows can both matter even though the ring shows just one.
 * A model's separate limit doesn't block the entire account. */
export function agentAccountUsage(
	provider: Provider,
	id: string | undefined,
	now: number,
	report?: UsageRecentReport | null,
	reading?: RegisteredLoginReading,
) {
	if (!isCheckedProvider(provider) || (!id && !readsDefaultLogin(provider))) return;
	const local = report && accountLoginUsage(SERVED_LOGINS[provider](report), id);
	const remote = reading?.usage;
	const observed = remote && (remote.capturedAtMs ?? 0) > (local?.capturedAtMs ?? 0);
	const usage = observed ? remote : (local ?? remote);
	const meter =
		report && !observed
			? providerAccountMeter(provider, report, id, undefined, now, null)
			: registeredLoginMeter(usage ?? null, now, null);
	const general = usage && loginGeneralLimits(usage, now);
	const five = general?.usedPercent ?? (meter?.window === "5h" ? meter.pct : null);
	const week =
		general?.usedPercentWeekly ??
		(meter?.window === "weekly" ? meter.pct : report && !observed ? providerAccountWeeklyUse(provider, report, id, now) : null);
	const windows = [
		{ id: "5h", pct: five, reset: general?.resetsAt },
		{ id: "weekly", pct: week, reset: general?.weeklyResetsAt },
	] as const;
	const credits = usage?.credits;
	const full =
		!credits?.unlimited && !(credits?.balance && credits.balance > 0)
			? windows.find((w) => (meter?.full ? w.id === meter.full.window : limitReached(w.pct)))
			: undefined;
	const lines: { id: string; label: string; pct: number | null; separate?: boolean }[] = [];
	if (full) {
		const reset = full.reset ? fmtReset(full.reset, now) : meter?.resetLabel;
		const when =
			full.id === "weekly" && full.reset
				? weekdayResetLabel(full.reset, now, currentLang())
				: reset && t("usage.reset.inlineShort", { reset: usageDurationLabel(reset) ?? reset });
		const limit = t(full.id === "weekly" ? "settings.agents.weeklyLimit" : "settings.agents.shortLimit");
		lines.push({ id: full.id, label: [limit, when].filter(Boolean).join(" · "), pct: null });
	} else {
		for (const { id, pct } of windows) {
			if (pct != null) lines.push({ id, label: usageWindowLabel(id)!, pct });
		}
	}
	if (meter) {
		for (const separate of meter.separate) {
			const view = separateLimitView(separate, t("usage.limit.another"));
			lines.push({ id: view.id, label: view.label, pct: view.pct, separate: true });
		}
		if (!lines.length) {
			const { generalReset, separate } = accountLimitLines(meter, t("usage.limit.another"), now, currentLang());
			if (generalReset) lines.push(generalReset);
			for (const line of separate) lines.push({ ...line, separate: true });
		}
	}
	const captured = usage?.capturedAtMs && usage.capturedAtMs / 1000;
	const ago = captured && now - captured > USAGE_OBSERVATION_FRESH_FOR_SECONDS ? usageDurationLabel(fmtAgo(captured, now)) : null;
	const note = meter?.unchecked
		? uncheckedUsageNote(meter.unchecked, now, currentLang())
		: ago && lines.length
			? { label: t("settings.agents.readAgo", { ago }), hint: "" }
			: undefined;
	const highest = Math.max(five ?? -1, week ?? -1);
	const used = highest >= 0 ? highest : Math.max(-1, ...lines.map((line) => line.pct ?? -1));
	return { lines, note, used, full: !!full };
}

export type AccountUse = ReturnType<typeof agentAccountUsage>;

export function accountUsageSummary(rows: readonly { blocked: boolean; use: AccountUse }[], system: AccountUse) {
	if (rows.length > 1) {
		const known = rows.filter((row) => row.use && row.use.used >= 0);
		if (!known.length) return;
		const count = known.filter((row) => !row.blocked && !row.use?.full).length;
		return t("settings.agents.room", { count, total: rows.length });
	}
	const single = rows.length ? rows[0].use : system;
	if (rows[0]?.blocked || !single || single.used < 0) return;
	return single.lines.map((line) => (line.pct === null ? line.label : `${line.label} ${Math.round(line.pct)}%`)).join(" · ");
}
