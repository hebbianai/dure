export type AccountUsageByAgentProvider = "claude" | "codex";

export declare const ACCOUNT_USAGE_BY_AGENT_OPERATION: "account_usage.by_agent";
export declare const ACCOUNT_USAGE_BY_AGENT_CAPABILITY: "account_usage.by_agent.v1";
export declare const ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY: "account_usage.by_agent.compare.v1";
export declare const ACCOUNT_USAGE_BY_AGENT_MODELS_CAPABILITY: "account_usage.by_agent.models.v1";
export declare const ACCOUNT_USAGE_BY_AGENT_MIN_HOURS: number;
export declare const ACCOUNT_USAGE_BY_AGENT_MAX_HOURS: number;

export interface AccountUsageTotals {
	readonly calls: number;
	readonly input: number;
	readonly cached: number;
	readonly cacheWrite: number | null;
	readonly output: number;
}

export interface AccountUsageBreakdown {
	readonly itself: AccountUsageTotals;
	readonly forks: AccountUsageTotals;
	readonly unknown: AccountUsageTotals;
}

export interface AccountUsageLoginRow extends AccountUsageTotals {
	readonly providerId: AccountUsageByAgentProvider;
	readonly accountId: string | null;
	readonly agentId: string | null;
	readonly agentName: string | null;
	readonly firstAtMs: number;
	readonly lastAtMs: number;
	readonly uncertain: boolean;
	readonly breakdown?: AccountUsageBreakdown;
}

export interface AccountUsageCompaction {
	readonly count: number;
	readonly paired: number;
	readonly medianBeforeTokens: number | null;
	readonly medianAfterTokens: number | null;
	readonly intervals: number;
	readonly medianIntervalMs: number | null;
}

export interface AccountUsageModelRow extends AccountUsageTotals {
	readonly compaction?: AccountUsageCompaction;
	readonly providerId: AccountUsageByAgentProvider;
	readonly model: string | null;
	readonly modelTokens: number | null;
	readonly breakdown: AccountUsageBreakdown;
}

export interface AccountUsageAgentRow {
	readonly agentId: string | null;
	readonly agentName: string | null;
	readonly loginCount: number;
	readonly uncertain: boolean;
	readonly models: readonly AccountUsageModelRow[];
}

export interface AccountUsageWindow {
	readonly fromMs: number;
	readonly toMs: number;
	readonly complete: boolean;
	readonly resumable: boolean;
	readonly rows: AccountUsageLoginRow[];
	readonly unknownAccountCalls?: number;
	readonly agents?: AccountUsageAgentRow[];
}

export interface AccountUsageByAgentSnapshot extends AccountUsageWindow {
	readonly previous?: AccountUsageWindow;
}

export interface ParseAccountUsageByAgentOptions {
	readonly providerId?: AccountUsageByAgentProvider;
	readonly accountId?: string;
	readonly compare?: boolean;
	readonly models?: boolean | "required" | "optional" | "none";
}

export declare function accountUsageTokens(row: Pick<AccountUsageTotals, "input" | "cached" | "cacheWrite" | "output">): number;
export declare function accountUsageModelShare(model: AccountUsageModelRow | undefined, complete: boolean): number | null;
export declare function accountUsageForkShare(model: AccountUsageModelRow | undefined, complete: boolean): number | null;
export declare function parseAccountUsageByAgentSnapshot(
	result: unknown,
	options?: ParseAccountUsageByAgentOptions,
): AccountUsageByAgentSnapshot | null;
export declare function hasAccountUsageRows(result: AccountUsageByAgentSnapshot): boolean;
export declare function omittedAccountUsageCalls(result: AccountUsageByAgentSnapshot): number;
