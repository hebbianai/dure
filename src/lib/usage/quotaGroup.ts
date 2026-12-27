import { fullGroupWindow, quotaGroupForModel } from "../../../cli/lib/contracts/account-switch-limit.mjs";
export { quotaGroupForModel } from "../../../cli/lib/contracts/account-switch-limit.mjs";
import type { AccountLoginUsage, UsageRecentReport } from "@/lib/ipc";
import { accountLoginUsage } from "@/lib/usage/accountUsageSnapshots";
import type { RegisteredLoginUsage } from "@/lib/usage/registeredLoginUsage";
import type { Provider } from "@/types";

/** Where a usage report keeps a provider's quotas per group of models, for
 * the providers that report them (Antigravity's Dure accounts). */
const QUOTA_GROUP_READINGS: Partial<
	Record<Provider, (report: UsageRecentReport) => readonly AccountLoginUsage[] | undefined>
> = {
	antigravity: (report) => report.antigravityLogins,
};

/** Whether the provider reports its quotas per group of models. */
export function reportsQuotaGroups(provider: Provider): boolean {
	return QUOTA_GROUP_READINGS[provider] != null;
}

/** One account's latest reading of its quota groups, as the backend's
 * reader serves it, if the provider reports them. */
export function accountQuotaGroups(
	provider: Provider,
	report: UsageRecentReport,
	credentialId: string,
): RegisteredLoginUsage | null {
	return accountLoginUsage(QUOTA_GROUP_READINGS[provider]?.(report), credentialId);
}

/** The quota group of `model` an account's latest reading shows used up,
 * and when it runs again, as the backend reads a login's (`used_up_group`):
 * a group stops while any of its windows reads full, and runs again once
 * the last full one resets. Null for a model with no group, a group with
 * room, or a full window with no reset time ahead, since then when it runs
 * again is not known (#1925). */
export function exhaustedQuotaGroup(
	usage: RegisteredLoginUsage | null,
	model: string | null | undefined,
	nowSec: number,
): { group: string; resetsAt: number } | null {
	const full = fullGroupWindow(usage, model, nowSec * 1000);
	return full ? { group: full.group, resetsAt: full.resetsAtMs / 1000 } : null;
}

/** The groups a login's limits cover, for an agent that runs a model of
 * `own`: every group the latest reading names, and those it shows room in,
 * where another model goes on with the same login (#4621). */
export interface ModelGroups {
	readonly own: string;
	readonly names: readonly string[];
	readonly withRoom: readonly string[];
}

/** The groups of `usage` around `model`; none for a login without limits per
 * group, or a model of no known group. A group with no reading, or a full
 * window that doesn't say when it resets, shows no room. */
export function modelGroups(
	usage: RegisteredLoginUsage,
	model: string | null | undefined,
	nowMs: number,
): ModelGroups | undefined {
	const names = [
		...new Set([...(usage.quotaGroups ?? []), ...(usage.groupWindows ?? []).map(({ group }) => group)]),
	];
	const own = quotaGroupForModel(model, names);
	if (own === null) return undefined;
	const withRoom = names.filter((name) => {
		const windows = usage.groupWindows.filter(({ group }) => group === name);
		return (
			name !== own &&
			windows.length > 0 &&
			windows.every(
				({ usedPercent, resetsAtMs }) => usedPercent < 100 || (resetsAtMs !== null && resetsAtMs <= nowMs),
			)
		);
	});
	return { own, names, withRoom };
}

/** The first of `models`, in the provider's own order, that a group with room
 * covers. */
export function modelWithRoom<M extends { readonly value: string }>(
	groups: ModelGroups,
	models: readonly M[],
): M | undefined {
	return models.find(({ value }) => {
		const group = quotaGroupForModel(value, groups.names);
		return group !== null && groups.withRoom.includes(group);
	});
}
