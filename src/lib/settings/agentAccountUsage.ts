import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import type { UsageRecentReport } from "@/lib/ipc";
import { currentLang, t } from "@/lib/i18n";
import { accountLoginUsage, accountUsageCheck, uncheckedUsage, SERVED_LOGINS, USAGE_OBSERVATION_FRESH_FOR_SECONDS } from "@/lib/usage/accountUsageSnapshots";
import { isCheckedProvider, readsDefaultLogin } from "@/lib/usage/accountUsageProfiles";
import {
	providerAccountMeter,
	registeredLoginMeter,
	loginGeneralLimits,
	providerAccountWeeklyUse,
	separateLimitSummary,
} from "@/lib/usage/accountUsageMeter";
import {
	accountLimitLines,
	separateLimitView,
	uncheckedUsageNote,
	usageDurationLabel,
	usageWindowLabel,
} from "@/lib/usage/usageLabels";
import { fmtAgo, fmtReset } from "@/lib/usage/usageMeter";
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
	model: string | null = null,
) {
	if (!isCheckedProvider(provider) || (!id && !readsDefaultLogin(provider))) return;
	const local = report && accountLoginUsage(SERVED_LOGINS[provider](report), id);
	const remote = reading?.usage;
	const observed = remote && (remote.capturedAtMs ?? 0) > (local?.capturedAtMs ?? 0);
	const usage = observed ? remote : (local ?? remote);
	const meter =
		report && !observed
			? providerAccountMeter(provider, report, id, undefined, now, model)
			: registeredLoginMeter(usage ?? null, now, model);
	const captured = usage?.capturedAtMs && usage.capturedAtMs / 1000;
	const unchecked = meter?.unchecked ?? uncheckedUsage(accountUsageCheck(usage ?? null), captured ?? null);
	const general = usage && loginGeneralLimits(usage, now);
	const five = general?.usedPercent ?? (meter?.window === "5h" ? meter.pct : null);
	const week =
		general?.usedPercentWeekly ??
		(meter?.window === "weekly" ? meter.pct : report && !observed ? providerAccountWeeklyUse(provider, report, id, now) : null);
	const full = meter?.full;
	const lines: { id: string; label: string; pct: number | null; separate?: boolean }[] = [];
	if (full) {
		const reset = full.resetsAtMs / 1000;
		const weekly = full.window === "weekly";
		const resetsIn = usageDurationLabel(fmtReset(reset, now));
		const limit = [full.scope, t(weekly ? "settings.agents.weeklyLimit" : "settings.agents.shortLimit")]
			.filter(Boolean)
			.join(" · ");
		lines.push({
			id: full.window,
			label: [
				limit,
				weekly
					? weekdayResetLabel(reset, now, currentLang(), true)
					: resetsIn && t("usage.reset.inlineShort", { reset: resetsIn }),
			]
				.filter(Boolean)
				.join(" · "),
			pct: null,
		});
	} else {
		for (const [id, pct] of [
			["5h", five],
			["weekly", week],
		] as const)
			if (pct != null) lines.push({ id, label: usageWindowLabel(id)!, pct });
	}
	if (meter) {
		for (const separate of meter.separate) {
			if (full?.scope && separate.limitName === full.scope && separate.window === full.window) continue;
			const view = separateLimitView(separate, t("usage.limit.another"));
			lines.push({ id: view.id, label: view.label, pct: view.pct, separate: true });
		}
		if (!lines.length) {
			const { generalReset, separate } = accountLimitLines(meter, t("usage.limit.another"), now, currentLang());
			if (generalReset) lines.push(generalReset);
			for (const line of separate) lines.push({ ...line, separate: true });
		}
	}
	const ago = captured && now - captured > USAGE_OBSERVATION_FRESH_FOR_SECONDS ? usageDurationLabel(fmtAgo(captured, now)) : null;
	const note = unchecked
		? uncheckedUsageNote(unchecked, now, currentLang())
		: ago && lines.length
			? { label: t("settings.agents.readAgo", { ago }), hint: "" }
			: undefined;
	if (!lines.length && !usage && report === undefined) return;
	if (
		!lines.length &&
		!unchecked &&
		usage &&
		!usage.fiveHour &&
		!usage.weekly &&
		!usage.groupWindows.length &&
		!usage.modelWeekly.length &&
		!usage.otherWindows.length
	)
		return;
	// A surviving weekly reading cannot establish room in a window that has reset.
	if (
		!full &&
		!unchecked &&
		usage &&
		((usage.fiveHour && general?.usedPercent == null) || (usage.weekly && general?.usedPercentWeekly == null))
	)
		return { lines: [], note, unchecked, used: -1, full: false };
	const highest = full ? 100 : Math.max(five ?? -1, week ?? -1);
	// Limits per group of models count by the group with the most room, as the ring's do.
	const summary = meter && separateLimitSummary(meter);
	const room = summary?.group === undefined ? null : summary.pct;
	const used = highest >= 0 ? highest : (room ?? Math.max(-1, ...lines.map((line) => line.pct ?? -1)));
	return { lines, note, unchecked, used, full: !!full };
}

export type AccountUse = ReturnType<typeof agentAccountUsage>;

export function accountAttention(rows: readonly { blocked: boolean; missing?: boolean }[], systemOut = false) {
	let signedOut = systemOut ? 1 : 0;
	let missing = 0;
	for (const row of rows) {
		if (row.missing) missing++;
		else if (row.blocked) signedOut++;
	}
	return [
		signedOut && t("settings.agents.signedOut", { count: signedOut }),
		missing && t(missing === 1 ? "settings.agents.folderOne" : "settings.agents.folders", { count: missing }),
	].filter(Boolean);
}

export function accountUsageSummary(
	rows: readonly { blocked: boolean; use: AccountUse }[],
	system: AccountUse,
	systemNext = false,
) {
	if (rows.length > 1) {
		// An idle login can still show its last numbers, but they cannot establish room.
		const known = rows.filter(({ use }) => use && !use.unchecked && use.used >= 0);
		const unread = rows.filter(({ blocked, use }) => !blocked && use && (use.unchecked || use.used < 0)).length;
		if (!known.length && !unread) return;
		const count = known.filter((row) => !row.blocked && !row.use?.full).length;
		if (unread) return t("settings.agents.roomUnread", { count, unread });
		return t("settings.agents.room", { count, total: rows.length });
	}
	const row = systemNext ? undefined : rows[0];
	const single = row ? row.use : system;
	if (row?.blocked || !single) return;
	if (single.unchecked) return t("usage.account.notCheckedYet");
	if (single.used < 0) return;
	return single.lines.map((line) => (line.pct === null ? line.label : `${line.label} ${Math.round(line.pct)}%`)).join(" · ");
}
