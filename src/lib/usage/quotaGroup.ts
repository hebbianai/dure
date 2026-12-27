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

/** The family word of a launch model's ID: its first run of letters, when
 * that run has two or more (`gemini-4-neon` → `gemini`). */
function familyWord(model: string): string | null {
	const word = /[a-z]+/iu.exec(model)?.[0];
	return word && word.length >= 2 ? word.toLowerCase() : null;
}

/** Which of a provider's quota groups limits `model`, as agy groups its
 * models ("Gemini Models", "Claude and GPT models", #1925): the one group
 * whose name holds the model's family word. A model with no family word, or
 * one no group or more than one group names, has none, so nothing is ever
 * read from a group the model may not belong to. The Rust copy reads the
 * same table, `crates/dure-app/testdata/provider-quota-group-v1.json`. */
export function quotaGroupForModel(
	model: string | null | undefined,
	groups: readonly string[],
): string | null {
	const word = model ? familyWord(model) : null;
	if (!word) return null;
	const named = groups.filter((group) =>
		group
			.toLowerCase()
			.split(/[^a-z0-9]+/u)
			.includes(word),
	);
	return named.length === 1 ? named[0] : null;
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
	if (!usage) return null;
	const group = quotaGroupForModel(model, [
		...new Set([
			...usage.quotaGroups,
			...usage.groupWindows.map((window) => window.group),
		]),
	]);
	const full = usage.groupWindows.filter(
		(window) => window.group === group && window.usedPercent >= 100,
	);
	const resets = full.map((window) => window.resetsAtMs);
	if (!group || full.length === 0) return null;
	if (resets.some((resetsAtMs) => resetsAtMs == null)) return null;
	const ahead = (resets as number[])
		.map((resetsAtMs) => resetsAtMs / 1000)
		.filter((resetsAt) => resetsAt > nowSec);
	return ahead.length > 0 ? { group, resetsAt: Math.max(...ahead) } : null;
}
