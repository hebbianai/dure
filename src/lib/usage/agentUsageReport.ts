import { compactDurationIn } from "@/lib/ui/compactDuration";
import { shortIds } from "../../../cli/lib/short-id.mjs";
import {
	type AccountUsageAgentRow,
	type AccountUsageBreakdown,
	type AccountUsageByAgentProvider,
	type AccountUsageByAgentSnapshot,
	type AccountUsageCompaction,
	type AccountUsageLoginRow,
	type AccountUsageModelRow,
	type AccountUsageTotals,
	accountUsageForkShare,
	accountUsageModelShare,
	accountUsageTokens,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";

export const AGENT_USAGE_HOUR_OPTIONS = [6, 24, 48, 168, 720] as const;
export type AgentUsageHours = (typeof AGENT_USAGE_HOUR_OPTIONS)[number];
export const DEFAULT_AGENT_USAGE_HOURS: AgentUsageHours = 24;

export interface AgentUsageWindowTotals extends AccountUsageTotals {
	readonly totalTokens: number;
	readonly breakdown: AccountUsageBreakdown | null;
}

interface AgentUsageModelView {
	readonly key: string;
	readonly providerId: AccountUsageByAgentProvider;
	readonly model: string | null;
	readonly current: AgentUsageWindowTotals | null;
	readonly previous: AgentUsageWindowTotals | null;
	readonly currentModelShare: number | null;
	readonly currentForkShare: number | null;
	readonly previousModelShare: number | null;
	readonly previousForkShare: number | null;
	readonly currentCompaction: AccountUsageCompaction | null;
	readonly previousCompaction: AccountUsageCompaction | null;
}

interface AgentUsageLoginView {
	readonly key: string;
	readonly providerId: AccountUsageByAgentProvider;
	readonly accountId: string | null;
	readonly current: AgentUsageWindowTotals | null;
	readonly previous: AgentUsageWindowTotals | null;
	readonly uncertain: boolean;
}

export interface AgentUsageEntryView {
	readonly key: string;
	readonly agentId: string | null;
	readonly agentName: string | null;
	readonly shortId: string | null;
	readonly knownLoginCount: number;
	readonly uncertain: boolean;
	readonly current: AgentUsageWindowTotals | null;
	readonly previous: AgentUsageWindowTotals | null;
	readonly models: readonly AgentUsageModelView[];
	readonly logins: readonly AgentUsageLoginView[];
	readonly hasSplit: boolean;
}

export interface AgentUsageReportView {
	readonly fromMs: number;
	readonly toMs: number;
	readonly currentComplete: boolean;
	readonly currentResumable: boolean;
	readonly hasCompare: boolean;
	readonly previousFromMs: number | null;
	readonly previousToMs: number | null;
	readonly previousComplete: boolean | null;
	readonly previousResumable: boolean;
	readonly compareSupported: boolean;
	readonly modelsSupported: boolean;
	readonly hasUncertain: boolean;
	readonly agents: readonly AgentUsageEntryView[];
}

function emptyTotals(cacheWriteKnown: boolean): AccountUsageTotals {
	return {
		calls: 0,
		input: 0,
		cached: 0,
		cacheWrite: cacheWriteKnown ? 0 : null,
		output: 0,
	};
}

function addTotals(
	target: AccountUsageTotals,
	addition: AccountUsageTotals,
): AccountUsageTotals {
	const cacheWrite =
		target.cacheWrite === null && addition.cacheWrite === null
			? null
			: (target.cacheWrite ?? 0) + (addition.cacheWrite ?? 0);
	return {
		calls: target.calls + addition.calls,
		input: target.input + addition.input,
		cached: target.cached + addition.cached,
		cacheWrite,
		output: target.output + addition.output,
	};
}

function sumBreakdowns(
	left: AccountUsageBreakdown | null,
	right: AccountUsageBreakdown | undefined,
): AccountUsageBreakdown | null {
	if (!right) return left;
	if (!left) return right;
	return {
		itself: addTotals(left.itself, right.itself),
		forks: addTotals(left.forks, right.forks),
		unknown: addTotals(left.unknown, right.unknown),
	};
}

function toWindowTotals(
	row: AccountUsageTotals & { readonly breakdown?: AccountUsageBreakdown },
): AgentUsageWindowTotals {
	return {
		calls: row.calls,
		input: row.input,
		cached: row.cached,
		cacheWrite: row.cacheWrite,
		output: row.output,
		totalTokens: accountUsageTokens(row),
		breakdown: row.breakdown ?? null,
	};
}

function aggregateWindowRows(
	rows: readonly (AccountUsageTotals & {
		readonly breakdown?: AccountUsageBreakdown;
	})[],
): AgentUsageWindowTotals | null {
	if (!rows.length) return null;
	let totals = emptyTotals(false);
	let breakdown: AccountUsageBreakdown | null = null;
	let allHaveBreakdown = true;
	for (const row of rows) {
		totals = addTotals(totals, row);
		if (row.breakdown) {
			breakdown = sumBreakdowns(breakdown, row.breakdown);
		} else {
			allHaveBreakdown = false;
		}
	}
	return {
		...totals,
		totalTokens: accountUsageTokens(totals),
		breakdown: allHaveBreakdown ? breakdown : null,
	};
}

function hasNonOwnSplit(totals: AgentUsageWindowTotals | null): boolean {
	if (!totals?.breakdown) return false;
	return (
		totals.breakdown.forks.calls > 0 || totals.breakdown.unknown.calls > 0
	);
}

function modelPairKey(
	providerId: AccountUsageByAgentProvider,
	model: string | null,
): string {
	return `${providerId}\u0000${model ?? ""}`;
}

function loginPairKey(
	providerId: AccountUsageByAgentProvider,
	accountId: string | null,
): string {
	return `${providerId}\u0000${accountId ?? ""}`;
}

interface AgentBucket {
	agentId: string | null;
	agentName: string | null;
	currentAgent?: AccountUsageAgentRow;
	previousAgent?: AccountUsageAgentRow;
	currentRows: AccountUsageLoginRow[];
	previousRows: AccountUsageLoginRow[];
}

function buildModelViews(
	currentAgent: AccountUsageAgentRow | undefined,
	previousAgent: AccountUsageAgentRow | undefined,
	currentComplete: boolean,
	previousComplete: boolean,
): AgentUsageModelView[] {
	const pairs = new Map<
		string,
		{
			providerId: AccountUsageByAgentProvider;
			model: string | null;
			current?: AccountUsageModelRow;
			previous?: AccountUsageModelRow;
		}
	>();
	for (const entry of currentAgent?.models ?? []) {
		const key = modelPairKey(entry.providerId, entry.model);
		pairs.set(key, {
			providerId: entry.providerId,
			model: entry.model,
			current: entry,
		});
	}
	for (const entry of previousAgent?.models ?? []) {
		const key = modelPairKey(entry.providerId, entry.model);
		const existing = pairs.get(key);
		if (existing) {
			existing.previous = entry;
		} else {
			pairs.set(key, {
				providerId: entry.providerId,
				model: entry.model,
				previous: entry,
			});
		}
	}
	return [...pairs.entries()]
		.map(([key, pair]) => ({
			key,
			providerId: pair.providerId,
			model: pair.model,
			current: pair.current ? toWindowTotals(pair.current) : null,
			previous: pair.previous ? toWindowTotals(pair.previous) : null,
			currentModelShare: accountUsageModelShare(pair.current, currentComplete),
			currentForkShare: accountUsageForkShare(pair.current, currentComplete),
			previousModelShare: accountUsageModelShare(
				pair.previous,
				previousComplete,
			),
			previousForkShare: accountUsageForkShare(pair.previous, previousComplete),
			currentCompaction: pair.current?.compaction ?? null,
			previousCompaction: pair.previous?.compaction ?? null,
		}))
		.sort(
			(a, b) =>
				(b.current?.totalTokens ?? -1) - (a.current?.totalTokens ?? -1) ||
				(b.previous?.totalTokens ?? -1) - (a.previous?.totalTokens ?? -1) ||
				a.providerId.localeCompare(b.providerId) ||
				(a.model ?? "").localeCompare(b.model ?? ""),
		);
}

function buildLoginViews(
	currentRows: readonly AccountUsageLoginRow[],
	previousRows: readonly AccountUsageLoginRow[],
): AgentUsageLoginView[] {
	const pairs = new Map<
		string,
		{
			providerId: AccountUsageByAgentProvider;
			accountId: string | null;
			current?: AccountUsageLoginRow;
			previous?: AccountUsageLoginRow;
		}
	>();
	for (const row of currentRows) {
		const key = loginPairKey(row.providerId, row.accountId);
		pairs.set(key, {
			providerId: row.providerId,
			accountId: row.accountId,
			current: row,
		});
	}
	for (const row of previousRows) {
		const key = loginPairKey(row.providerId, row.accountId);
		const existing = pairs.get(key);
		if (existing) {
			existing.previous = row;
		} else {
			pairs.set(key, {
				providerId: row.providerId,
				accountId: row.accountId,
				previous: row,
			});
		}
	}
	return [...pairs.entries()]
		.map(([key, pair]) => ({
			key,
			providerId: pair.providerId,
			accountId: pair.accountId,
			current: pair.current ? toWindowTotals(pair.current) : null,
			previous: pair.previous ? toWindowTotals(pair.previous) : null,
			uncertain: Boolean(pair.current?.uncertain || pair.previous?.uncertain),
		}))
		.sort(
			(a, b) =>
				(b.current?.totalTokens ?? -1) - (a.current?.totalTokens ?? -1) ||
				(b.previous?.totalTokens ?? -1) - (a.previous?.totalTokens ?? -1) ||
				a.providerId.localeCompare(b.providerId) ||
				(a.accountId ?? "").localeCompare(b.accountId ?? ""),
		);
}

/**
 * Project one backend's `account_usage.by_agent` snapshot into one unified list
 * per backend with prior-span comparison, own/fork/unknown split, per-model
 * rows (when `models.v1` is available), and per-login detail from `rows`.
 */
export function buildAgentUsageReport(
	snapshot: AccountUsageByAgentSnapshot,
	{
		compareSupported = snapshot.previous !== undefined,
		modelsSupported = snapshot.agents !== undefined,
	}: {
		readonly compareSupported?: boolean;
		readonly modelsSupported?: boolean;
	} = {},
): AgentUsageReportView {
	const buckets = new Map<string | null, AgentBucket>();
	const ensureBucket = (
		agentId: string | null,
		agentName: string | null,
	): AgentBucket => {
		let bucket = buckets.get(agentId);
		if (!bucket) {
			bucket = {
				agentId,
				agentName,
				currentRows: [],
				previousRows: [],
			};
			buckets.set(agentId, bucket);
		} else if (!bucket.agentName && agentName) {
			bucket.agentName = agentName;
		}
		return bucket;
	};

	for (const agent of snapshot.agents ?? []) {
		const bucket = ensureBucket(agent.agentId, agent.agentName);
		bucket.currentAgent = agent;
		if (agent.agentName) bucket.agentName = agent.agentName;
	}
	for (const agent of snapshot.previous?.agents ?? []) {
		const bucket = ensureBucket(agent.agentId, agent.agentName);
		bucket.previousAgent = agent;
	}
	for (const row of snapshot.rows) {
		const bucket = ensureBucket(row.agentId, row.agentName);
		bucket.currentRows.push(row);
		if (row.agentName && !bucket.currentAgent) bucket.agentName = row.agentName;
	}
	for (const row of snapshot.previous?.rows ?? []) {
		const bucket = ensureBucket(row.agentId, row.agentName);
		bucket.previousRows.push(row);
	}

	const allAgentIds = [...buckets.keys()].filter(
		(id): id is string => id !== null,
	);
	const shorten = shortIds(allAgentIds);
	const previousComplete = snapshot.previous?.complete ?? false;

	const agents: AgentUsageEntryView[] = [...buckets.values()]
		.map((bucket) => {
			const models = modelsSupported
				? buildModelViews(
						bucket.currentAgent,
						bucket.previousAgent,
						snapshot.complete,
						previousComplete,
					)
				: [];
			const logins = buildLoginViews(bucket.currentRows, bucket.previousRows);
			const current = modelsSupported
				? bucket.currentAgent
					? aggregateWindowRows(bucket.currentAgent.models)
					: null
				: aggregateWindowRows(bucket.currentRows);
			const previous = modelsSupported
				? bucket.previousAgent
					? aggregateWindowRows(bucket.previousAgent.models)
					: null
				: aggregateWindowRows(bucket.previousRows);

			const knownLoginKeys = new Set<string>();
			for (const row of bucket.currentRows) {
				if (row.accountId !== null) {
					knownLoginKeys.add(loginPairKey(row.providerId, row.accountId));
				}
			}
			const knownLoginCount =
				bucket.currentAgent?.loginCount ??
				(knownLoginKeys.size || bucket.previousAgent?.loginCount || 0);

			const uncertain = Boolean(
				bucket.currentAgent?.uncertain ||
					bucket.previousAgent?.uncertain ||
					bucket.currentRows.some((r) => r.uncertain) ||
					bucket.previousRows.some((r) => r.uncertain),
			);

			const shortId =
				bucket.agentId && bucket.agentName !== bucket.agentId
					? shorten(bucket.agentId)
					: null;

			return {
				key: bucket.agentId ?? "__unattributed__",
				agentId: bucket.agentId,
				agentName: bucket.agentName,
				shortId,
				knownLoginCount,
				uncertain,
				current,
				previous,
				models,
				logins,
				hasSplit: hasNonOwnSplit(current) || hasNonOwnSplit(previous),
			};
		})
		.sort(
			(a, b) =>
				(b.current?.totalTokens ?? -1) - (a.current?.totalTokens ?? -1) ||
				(b.previous?.totalTokens ?? -1) - (a.previous?.totalTokens ?? -1) ||
				(b.current?.calls ?? -1) - (a.current?.calls ?? -1) ||
				(a.agentName ?? "").localeCompare(b.agentName ?? "") ||
				(a.agentId ?? "").localeCompare(b.agentId ?? ""),
		);

	return {
		fromMs: snapshot.fromMs,
		toMs: snapshot.toMs,
		currentComplete: snapshot.complete,
		currentResumable: snapshot.resumable,
		hasCompare: snapshot.previous !== undefined,
		previousFromMs: snapshot.previous?.fromMs ?? null,
		previousToMs: snapshot.previous?.toMs ?? null,
		previousComplete: snapshot.previous ? snapshot.previous.complete : null,
		previousResumable: snapshot.previous?.resumable ?? false,
		compareSupported,
		modelsSupported,
		hasUncertain: agents.some((agent) => agent.uncertain),
		agents,
	};
}

/**
 * Determine how a missing metric cell should be rendered for a given window.
 * A missing row in a complete window is confirmed `0`; in an incomplete window
 * it is unavailable (`—`) and must never be presented as `0`.
 */
export function missingWindowMetric(windowComplete: boolean): "zero" | "unavailable" {
	return windowComplete ? "zero" : "unavailable";
}

/**
 * Format a median elapsed compaction interval in milliseconds in the caller's
 * language, keeping at most two adjacent units and rounding across boundaries
 * (e.g. 59.6s → 1 min, 23h 59m 50s → 1 day).
 */
export function formatCompactionElapsedMs(ms: number, language: string): string {
	const totalSeconds = Math.max(0, Math.round(ms / 1000));
	if (totalSeconds < 60) {
		return compactDurationIn(language, [[totalSeconds, "second"]]);
	}
	if (totalSeconds < 3600) {
		return compactDurationIn(language, [
			[Math.floor(totalSeconds / 60), "minute"],
			[totalSeconds % 60, "second"],
		]);
	}
	const totalMinutes = Math.round(ms / 60_000);
	if (totalMinutes < 24 * 60) {
		return compactDurationIn(language, [
			[Math.floor(totalMinutes / 60), "hour"],
			[totalMinutes % 60, "minute"],
		]);
	}
	const totalHours = Math.round(ms / 3_600_000);
	return compactDurationIn(language, [
		[Math.floor(totalHours / 24), "day"],
		[totalHours % 24, "hour"],
	]);
}
