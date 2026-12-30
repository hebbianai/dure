// Pure state and display helpers for "Accounts for each project" (#4643).
import {
	PROVIDER_DEFAULT_ACCOUNT_ID,
	type AccountKeeps,
	type ProjectAccountsGetResultV1,
	type ProjectAccountsOutsideAgentV1,
	type ProjectAllowedAccountV1,
} from "@/lib/ipc/dureProjectAccounts";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";

export const DEFAULT_ACCOUNT_ID = PROVIDER_DEFAULT_ACCOUNT_ID;
const MAX_OUTSIDE_AGENTS_NAMED = 3;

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
interface ProjectAccountSummaryItem {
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

/** Distinct checkbox key for a saved entry that does not match any current
 * login (removed slot, or same slot re-signed into another provider account).
 * Never collides with `accountEntryKey` so a re-signed login starts unticked. */
export function removedEntryKey(
	entry: Pick<
		ProjectAllowedAccountV1,
		"providerId" | "accountId" | "providerIdentity"
	>,
): string {
	return `removed\0${entry.providerId}\0${entry.accountId}\0${entry.providerIdentity ?? ""}`;
}

function savedIdentityKey(
	entry: Pick<
		ProjectAllowedAccountV1,
		"providerId" | "accountId" | "providerIdentity"
	>,
): string {
	return `${entry.providerId}\0${entry.accountId}\0${entry.providerIdentity ?? ""}`;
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

/** Initial checkbox selection when opening the in-place editor: saved entries
 * matching a current login tick that login's box; removed or re-signed entries
 * tick only their separate `removedEntryKey` box so a new login in the same
 * slot starts unticked (#4643). */
export function initialSelectedProjectAccountKeys(
	saved: readonly ProjectAllowedAccountV1[],
	available: readonly SelectableProjectAccount[],
): ReadonlySet<string> {
	const keys = new Set<string>();
	for (const entry of saved) {
		const match = available.find((candidate) =>
			savedEntryMatchesAccount(entry, candidate),
		);
		if (match) {
			keys.add(accountEntryKey(match.providerId, match.accountId));
		} else {
			keys.add(removedEntryKey(entry));
		}
	}
	return keys;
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
		const key = savedIdentityKey(entry);
		if (!list.some((item) => item.key === key)) {
			list.push({ key, label, warn });
			groups.set(entry.providerId, list);
		}
	}
	return [...groups.entries()].map(([providerId, items]) => ({
		providerId,
		providerLabel: PROVIDERS[providerId as Provider]?.label ?? providerId,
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
 * that the person left checked in the editor. When a current login's identity
 * could not be read (for example on a transient fallback list), any saved
 * `providerIdentity` from `existingSaved` for that slot is preserved rather
 * than dropped (#4643). */
export function buildSavedProjectAccounts(
	selectedKeys: ReadonlySet<string>,
	available: readonly SelectableProjectAccount[],
	preservedRemoved: readonly ProjectAllowedAccountV1[],
	existingSaved: readonly ProjectAllowedAccountV1[] = [],
): ProjectAllowedAccountV1[] {
	const out: ProjectAllowedAccountV1[] = [];
	const seen = new Set<string>();
	const push = (entry: ProjectAllowedAccountV1) => {
		const idKey = savedIdentityKey(entry);
		if (seen.has(idKey)) return;
		seen.add(idKey);
		out.push({
			providerId: entry.providerId,
			accountId: entry.accountId,
			...(entry.providerIdentity
				? { providerIdentity: entry.providerIdentity }
				: {}),
		});
	};
	for (const candidate of available) {
		const key = accountEntryKey(candidate.providerId, candidate.accountId);
		if (!selectedKeys.has(key)) continue;
		if (!candidate.providerIdentity) {
			const preservedIdentities = existingSaved.filter(
				(entry) =>
					entry.providerId === candidate.providerId &&
					entry.accountId === candidate.accountId &&
					Boolean(entry.providerIdentity),
			);
			if (preservedIdentities.length > 0) {
				for (const entry of preservedIdentities) push(entry);
				continue;
			}
		}
		push({
			providerId: candidate.providerId,
			accountId: candidate.accountId,
			...(candidate.providerIdentity
				? { providerIdentity: candidate.providerIdentity }
				: {}),
		});
	}
	for (const removed of preservedRemoved) {
		const key = removedEntryKey(removed);
		if (!selectedKeys.has(key)) continue;
		push(removed);
	}
	return out;
}

export interface ResolvedProjectAccountsRow {
	readonly projectId: string;
	readonly projectName: string;
	readonly restricted: boolean;
	readonly accounts: readonly ProjectAllowedAccountV1[];
	readonly outsideAgents: readonly ProjectAccountsOutsideAgentV1[];
	readonly unreadable?: boolean;
	readonly loadFailed?: boolean;
}

/** Resolves one project row from `project_accounts.list` summary plus its
 * per-project `project_accounts.get` read. Fail-closed: if the list reported
 * a record for the project or any unreadable record on disk and the per-project
 * read failed for another reason or returned null, the row is marked
 * `loadFailed` rather than falling back to "Any account" (#4643). */
export function resolveProjectAccountsRowState({
	projectId,
	projectName,
	needsDetailRead,
	detail,
	readError,
	isUnreadable,
}: {
	readonly projectId: string;
	readonly projectName: string;
	readonly needsDetailRead: boolean;
	readonly detail: ProjectAccountsGetResultV1 | null;
	readonly readError: unknown;
	readonly isUnreadable: (error: unknown) => boolean;
}): ResolvedProjectAccountsRow {
	if (!needsDetailRead) {
		return {
			projectId,
			projectName,
			restricted: false,
			accounts: [],
			outsideAgents: [],
		};
	}
	if (readError !== undefined) {
		if (isUnreadable(readError)) {
			return {
				projectId,
				projectName,
				restricted: true,
				accounts: [],
				outsideAgents: [],
				unreadable: true,
			};
		}
		return {
			projectId,
			projectName,
			restricted: true,
			accounts: [],
			outsideAgents: [],
			loadFailed: true,
		};
	}
	if (!detail) {
		return {
			projectId,
			projectName,
			restricted: true,
			accounts: [],
			outsideAgents: [],
			loadFailed: true,
		};
	}
	return {
		projectId,
		projectName,
		restricted: detail.restricted,
		accounts: detail.accounts,
		outsideAgents: detail.outsideAgents,
	};
}

/** Unlike a grant, either a slot or a known identity can exclude a login. */
export function sameKeptAccount(
	a: ProjectAllowedAccountV1,
	b: ProjectAllowedAccountV1,
) {
	return (
		a.providerId === b.providerId &&
		(a.accountId === b.accountId ||
			Boolean(a.providerIdentity && a.providerIdentity === b.providerIdentity))
	);
}

export function keptProjectNames(
	ids: readonly string[],
	projects: readonly ResolvedProjectAccountsRow[],
	compact = false,
) {
	const names = ids.map(
		(id) => projects.find((p) => p.projectId === id)?.projectName ?? id,
	);
	return compact && names.length > 3
		? t("settings.accountKeep.more", {
				projects: names.slice(0, 2).join(", "),
				count: names.length - 2,
			})
		: names.join(", ");
}

/** The agents of projects left out that are on the account now. */
export function keepOutsideAgentsLine(
	account: ProjectAllowedAccountV1,
	ids: readonly string[],
	projects: readonly ResolvedProjectAccountsRow[],
	keeps: AccountKeeps,
): string | undefined {
	if (!ids.length) return undefined;
	const agents = keeps.agents
		.filter((a) => !ids.includes(a.projectId) && sameKeptAccount(account, a))
		.map((a) =>
			t("settings.accountKeep.agentOf", {
				agent: a.name,
				project: keptProjectNames([a.projectId], projects),
			}),
		);
	if (!agents.length) return undefined;
	return t(
		agents.length === 1
			? "settings.accountKeep.outside"
			: "settings.accountKeep.outsideSeveral",
		{ agents: agents.join(", ") },
	);
}

export function keepWarnings(
	account: ProjectAllowedAccountV1 & { label: string },
	ids: readonly string[],
	projects: readonly ResolvedProjectAccountsRow[],
	available: readonly SelectableProjectAccount[],
	keeps: AccountKeeps,
) {
	if (!ids.length) return [];
	const outside = (id: string) => !ids.includes(id);
	const affected = projects.filter(
		(p) =>
			outside(p.projectId) &&
			p.accounts.some((a) => sameKeptAccount(a, account)),
	);
	const lines: string[] = [];
	const names = (rows: typeof affected) =>
		rows.map((p) => p.projectName).join(", ");
	if (affected.length) {
		lines.push(
			t("settings.accountKeep.conflict", {
				account: account.label,
				project: names(affected),
				projects: keptProjectNames(ids, projects),
			}),
		);
		const empty = affected.filter(
			(p) =>
				!available.some(
					(candidate) =>
						!sameKeptAccount(account, candidate) &&
						p.accounts.some((a) => savedEntryMatchesAccount(a, candidate)) &&
						!keeps.records.some(
							(r) =>
								sameKeptAccount(r.account, candidate) &&
								!r.projectIds.includes(p.projectId),
						),
				),
		);
		if (empty.length)
			lines.push(t("settings.accountKeep.empty", { project: names(empty) }));
	}
	const schedules = keeps.schedules
		.filter((s) => outside(s.projectId) && sameKeptAccount(account, s))
		.map((s) => s.name);
	if (schedules.length)
		lines.push(
			t("settings.accountKeep.schedules", {
				account: account.label,
				schedules: schedules.join(", "),
			}),
		);
	return lines;
}
