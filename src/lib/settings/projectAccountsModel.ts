// Pure state and display helpers for "Accounts for each project" (#4643).
import {
	PROVIDER_DEFAULT_ACCOUNT_ID,
	type ProjectAccountsOutsideAgentV1,
	type ProjectAllowedAccountV1,
} from "@/lib/ipc/dureProjectAccounts";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";

export const DEFAULT_ACCOUNT_ID = PROVIDER_DEFAULT_ACCOUNT_ID;
export const MAX_OUTSIDE_AGENTS_NAMED = 3;

/** One selectable account under a provider in the project-accounts editor. */
export interface SelectableProjectAccount {
	readonly providerId: Provider;
	/** `"default"` for the provider's system login, or registered account ID. */
	readonly accountId: string;
	/** Display label shown in the row summary and checklist. */
	readonly label: string;
	/** Exact provider account + org identity (`group_identity`), if observed. */
	readonly providerIdentity?: string;
	/** Optional secondary state in the editor ("signed out", "full until ..."). */
	readonly status?: {
		readonly kind: "signed_out" | "full";
		readonly text: string;
	};
}

/** One entry rendered inside a row's summary for a restricted project. */
export interface ProjectAccountSummaryItem {
	readonly key: string;
	readonly label: string;
	readonly warn?: "removed" | "signed_out";
}

export interface ProjectAccountSummaryGroup {
	readonly providerId: string;
	readonly providerLabel: string;
	readonly items: readonly ProjectAccountSummaryItem[];
}

export function accountEntryKey(providerId: string, accountId: string): string {
	return `${providerId}\0${accountId}`;
}

/** Whether a saved project-account entry matches a known selectable account
 * (by exact provider+org identity when both are known, else by account ID).
 * A slot re-signed into a different provider account/organization never
 * matches the saved entry, matching backend enforcement (#4643). */
export function savedEntryMatchesAccount(
	saved: ProjectAllowedAccountV1,
	candidate: SelectableProjectAccount,
): boolean {
	if (saved.providerId !== candidate.providerId) return false;
	if (saved.providerIdentity && candidate.providerIdentity) {
		return saved.providerIdentity === candidate.providerIdentity;
	}
	return saved.accountId === candidate.accountId;
}

/** Resolves saved entries into provider-grouped summary items, marking removed
 * or signed-out entries so they render in the warn colour without vanishing. */
export function summarizeProjectAccounts(
	saved: readonly ProjectAllowedAccountV1[],
	available: readonly SelectableProjectAccount[],
): readonly ProjectAccountSummaryGroup[] {
	const groups = new Map<string, ProjectAccountSummaryItem[]>();
	for (const entry of saved) {
		const match = available.find((candidate) =>
			savedEntryMatchesAccount(entry, candidate),
		);
		const label = match
			? match.label
			: entry.accountId === DEFAULT_ACCOUNT_ID
				? t("common.systemDefault")
				: entry.accountId;
		const warn: ProjectAccountSummaryItem["warn"] = !match
			? "removed"
			: match.status?.kind === "signed_out"
				? "signed_out"
				: undefined;
		const list = groups.get(entry.providerId) ?? [];
		const key = accountEntryKey(entry.providerId, entry.accountId);
		if (!list.some((item) => item.key === key)) {
			list.push({ key, label, warn });
			groups.set(entry.providerId, list);
		}
	}
	return [...groups.entries()].map(([providerId, items]) => ({
		providerId,
		providerLabel:
			PROVIDERS[providerId as Provider]?.label ?? providerId,
		items,
	}));
}

/** Formats the running agents outside a project's set, naming up to 3 agents
 * (or all 4 when there is only 1 more, since a name takes no more room than
 * "and 1 more") and summarizing 2+ extra agents with `and {count} more`. */
export function formatOutsideAgentsList(
	agents: readonly ProjectAccountsOutsideAgentV1[],
	resolveAccountLabel: (providerId: string, accountId: string) => string,
): string {
	const formatOne = (agent: ProjectAccountsOutsideAgentV1) =>
		`${agent.displayName} (${resolveAccountLabel(agent.providerId, agent.accountId)})`;
	const remaining = agents.length - MAX_OUTSIDE_AGENTS_NAMED;
	if (remaining <= 1) return agents.map(formatOne).join(", ");
	const named = agents
		.slice(0, MAX_OUTSIDE_AGENTS_NAMED)
		.map(formatOne)
		.join(", ");
	return t("settings.projectAccounts.outsideAgentsMore", {
		agents: named,
		count: remaining,
	});
}

/** Merges checked available accounts with any preserved removed saved entries
 * that the person left checked in the editor. */
export function buildSavedProjectAccounts(
	selectedKeys: ReadonlySet<string>,
	available: readonly SelectableProjectAccount[],
	preservedRemoved: readonly ProjectAllowedAccountV1[],
): ProjectAllowedAccountV1[] {
	const out: ProjectAllowedAccountV1[] = [];
	const seen = new Set<string>();
	for (const candidate of available) {
		const key = accountEntryKey(candidate.providerId, candidate.accountId);
		if (!selectedKeys.has(key) || seen.has(key)) continue;
		seen.add(key);
		out.push({
			providerId: candidate.providerId,
			accountId: candidate.accountId,
			...(candidate.providerIdentity
				? { providerIdentity: candidate.providerIdentity }
				: {}),
		});
	}
	for (const removed of preservedRemoved) {
		const key = accountEntryKey(removed.providerId, removed.accountId);
		if (!selectedKeys.has(key) || seen.has(key)) continue;
		seen.add(key);
		out.push({
			providerId: removed.providerId,
			accountId: removed.accountId,
			...(removed.providerIdentity
				? { providerIdentity: removed.providerIdentity }
				: {}),
		});
	}
	return out;
}
