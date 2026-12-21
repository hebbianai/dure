import type { AccountLoginUsage, CodexUsageSnapshot } from "@/lib/ipc";

/** A limit window by its share used and its reset, in epoch seconds. */
interface FixtureWindow {
	usedPercent: number;
	resetsAt: number | null;
}

interface FixtureLoginUsage {
	/** When the reading behind the 5-hour and weekly windows was captured. */
	capturedAt: number | null;
	fiveHour?: FixtureWindow | null;
	weekly?: FixtureWindow | null;
	modelWeekly?: (FixtureWindow & { model: string })[];
	otherWindows?: (FixtureWindow & { name: string })[];
	groupWindows?: (FixtureWindow & { group: string; window: string })[];
	quotaGroups?: string[];
	separateLimits?: {
		name: string | null;
		fiveHour: FixtureWindow | null;
		weekly: FixtureWindow | null;
	}[];
	resetWindows?: {
		kind: "fiveHour" | "weekly" | "modelWeekly" | "other";
		name?: string;
		resetAt: number;
	}[];
	credits?: { unlimited: boolean; balance: number | null } | null;
	lastCheck?: { checkedAt: number; error: string | null } | null;
}

const ms = (seconds: number | null) => (seconds === null ? null : seconds * 1000);

/** One account's limits as this computer's usage report serves them
 * (`claudeLogins`, `codexLogins`, `antigravityLogins`), in the shape the
 * backend's reader serializes, from times in epoch seconds. */
export function servedLogin(
	credentialId: string | null,
	{
		capturedAt,
		fiveHour = null,
		weekly = null,
		modelWeekly = [],
		otherWindows = [],
		groupWindows = [],
		quotaGroups = [],
		separateLimits = [],
		resetWindows = [],
		credits = null,
		lastCheck = null,
	}: FixtureLoginUsage,
): AccountLoginUsage {
	const window = (value: FixtureWindow) => ({
		usedPercent: value.usedPercent,
		resetsAtMs: ms(value.resetsAt),
		capturedAtMs: ms(capturedAt),
	});
	return {
		credentialId,
		usage: {
			capturedAtMs: ms(capturedAt),
			fiveHour: fiveHour && window(fiveHour),
			weekly: weekly && window(weekly),
			modelWeekly: modelWeekly.map((entry) => ({
				model: entry.model,
				...window(entry),
			})),
			otherWindows: otherWindows.map((entry) => ({
				name: entry.name,
				...window(entry),
			})),
			groupWindows: groupWindows.map((entry) => ({
				group: entry.group,
				window: entry.window,
				...window(entry),
			})),
			quotaGroups,
			separateLimits: separateLimits.map((limit) => ({
				name: limit.name,
				fiveHour: limit.fiveHour && window(limit.fiveHour),
				weekly: limit.weekly && window(limit.weekly),
			})),
			resetWindows: resetWindows.map((reset) => ({
				kind: reset.kind,
				...(reset.name === undefined ? {} : { name: reset.name }),
				resetAtMs: reset.resetAt * 1000,
				capturedAtMs: ms(capturedAt),
			})),
			credits,
			usageResetsAvailable: null,
			lastCheck: lastCheck && {
				checkedAtMs: lastCheck.checkedAt * 1000,
				error: lastCheck.error,
			},
			lastRenewal: null,
		},
	};
}

/** A Codex account's check as the usage report serves its limits
 * (`codexLogins`): the general "codex" limit's windows and credits, and each
 * other limit beside it, from the check's last success. */
export function codexLogin(snapshot: CodexUsageSnapshot): AccountLoginUsage {
	// A test's limit may leave fields out: a missing one was not read.
	const window = (
		usedPercent: number | null | undefined,
		resetsAt: number | null | undefined,
	) => (usedPercent == null ? null : { usedPercent, resetsAt: resetsAt ?? null });
	const limits = snapshot.capturedAt === null ? [] : snapshot.rateLimits;
	const general = limits.find((limit) => limit.limitId === "codex");
	const balance = Number(general?.credits?.balance ?? Number.NaN);
	return servedLogin(snapshot.credentialId, {
		capturedAt: snapshot.capturedAt,
		fiveHour: general ? window(general.usedPercent, general.resetsAt) : null,
		weekly: general
			? window(general.usedPercentWeekly, general.weeklyResetsAt)
			: null,
		separateLimits: limits
			.filter((limit) => limit.limitId !== "codex")
			.map((limit) => ({
				name: limit.limitName,
				fiveHour: window(limit.usedPercent, limit.resetsAt),
				weekly: window(limit.usedPercentWeekly, limit.weeklyResetsAt),
			})),
		credits: general?.credits
			? {
					unlimited: general.credits.unlimited,
					balance: Number.isFinite(balance) && balance >= 0 ? balance : null,
				}
			: null,
		lastCheck: snapshot.attemptedAt === null
			? null
			: { checkedAt: snapshot.attemptedAt, error: snapshot.error },
	});
}

/** A usage report with each Codex account's limits served from its
 * check (`codexLogins`), as the app serves them beside the checks, unless
 * the report gives its own. */
export function withCodexLogins<
	R extends { codexAccountSnapshots?: CodexUsageSnapshot[] },
>(report: R): R & { codexLogins: AccountLoginUsage[] } {
	return {
		codexLogins: (report.codexAccountSnapshots ?? []).map(codexLogin),
		...report,
	};
}
