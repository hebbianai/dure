import { fullGroupWindow, quotaFamilyWord, quotaGroupForModel } from "../../../cli/lib/contracts/account-switch-limit.mjs";
export { quotaGroupForModel } from "../../../cli/lib/contracts/account-switch-limit.mjs";
import type { AccountLoginUsage, UsageRecentReport } from "@/lib/ipc";
import { accountLoginUsage, USAGE_OBSERVATION_FRESH_FOR_SECONDS } from "@/lib/usage/accountUsageSnapshots";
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

/** Whether one quota limits both models: they are in the same one of the
 * account's `groups`, or of one family where those name no group for them. */
export function shareQuota(a: string, b: string, groups: readonly string[]): boolean {
	const group = quotaGroupForModel(a, groups);
	const other = quotaGroupForModel(b, groups);
	if (group !== null && other !== null) return group === other;
	const family = quotaFamilyWord(a);
	return a === b || (family !== null && family === quotaFamilyWord(b));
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

/** The groups of models a login's limits cover: every one its latest reading
 * names, and those it shows room in, where another model goes on with the
 * same login (#4621). */
export interface ModelGroups {
	readonly names: readonly string[];
	readonly withRoom: readonly string[];
}

/** Those groups around the model an agent runs. */
export interface ObservedModelGroups extends ModelGroups {
	/** The group of that model. */
	readonly own: string;
	/** The used-up ones, and when each runs again, where that is known. */
	readonly full: readonly { readonly group: string; readonly resetsAtMs?: number }[];
	readonly readAtMs: number | null;
}

/** The groups of `usage` around `model`; none for a login without limits per
 * group, or a model of no known group. A group with no reading, an old one, or
 * a full window that doesn't say when it resets has no room. */
export function modelGroups(
	usage: RegisteredLoginUsage,
	model: string | null | undefined,
	nowMs: number,
): ObservedModelGroups | undefined {
	const windows = usage.groupWindows ?? [];
	const names = [...new Set([...(usage.quotaGroups ?? []), ...windows.map(({ group }) => group)])];
	const own = quotaGroupForModel(model, names);
	if (own === null) return undefined;
	const ageMs = usage.capturedAtMs === null ? undefined : nowMs - usage.capturedAtMs;
	const fresh = ageMs !== undefined && ageMs >= 0 && ageMs <= USAGE_OBSERVATION_FRESH_FOR_SECONDS * 1000;
	const withRoom: string[] = [];
	const full: { group: string; resetsAtMs?: number }[] = [];
	for (const group of names) {
		const read = windows.filter((window) => window.group === group);
		const stops = read.filter(
			({ usedPercent, resetsAtMs }) => usedPercent >= 100 && (resetsAtMs === null || resetsAtMs > nowMs),
		);
		if (stops.length > 0) {
			const resets = stops.map(({ resetsAtMs }) => resetsAtMs);
			full.push({ group, ...(resets.every((at) => at !== null) && { resetsAtMs: Math.max(...resets) }) });
		} else if (fresh && read.length > 0) withRoom.push(group);
	}
	return { own, names, withRoom, full, readAtMs: usage.capturedAtMs };
}

/** The first of `models`, in the provider's own order, that a group with room
 * covers, beside the group `usedUp`. */
export function modelWithRoom<M extends { readonly value: string }>(
	groups: ModelGroups,
	usedUp: string | undefined,
	models: readonly M[],
): M | undefined {
	return models.find(({ value }) => {
		const group = quotaGroupForModel(value, groups.names);
		return group !== null && group !== usedUp && groups.withRoom.includes(group);
	});
}
