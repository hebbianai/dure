import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import {
	accountOfLoginId,
	directoryName,
} from "@/lib/agents/registeredLoginAccounts";
import type { AccountLoginIdentity } from "@/lib/ipc";
import type { AccountProfile, Provider } from "@/types";

const SHORT_ID_CHARS = 12;

export interface UsageAccountMenuCandidate {
	readonly id: string | undefined;
	readonly dir: string | undefined;
	readonly name: string;
	readonly account: AccountProfile | undefined;
	readonly isSystem: boolean;
	readonly identity: AccountLoginIdentity | null | undefined;
	readonly credentialGeneration?: string;
	readonly providerIdentity?: string;
}

export interface UsageAccountMenuRow {
	readonly id: string | undefined;
	readonly dir: string | undefined;
	readonly name: string;
	readonly account: AccountProfile | undefined;
	readonly isSystem: boolean;
	readonly label: string;
	readonly secondary?: string;
	readonly selected: boolean;
	readonly confirmedSignedOut: boolean;
	readonly key: string;
}

export interface UsageAccountMenuModel {
	readonly selectable: readonly UsageAccountMenuRow[];
	readonly alternateSources: readonly UsageAccountMenuRow[];
	readonly signedOut: readonly UsageAccountMenuRow[];
	readonly activeTrigger: { readonly label: string; readonly secondary?: string };
	readonly hasChoices: boolean;
	readonly radioValue: string;
}

interface ResolvedCandidate extends UsageAccountMenuCandidate {
	readonly selected: boolean;
	readonly confirmedSignedOut: boolean;
}

const norm = (value: string) => value.trim().toLowerCase();
const nonEmpty = (value: string | null | undefined) => value?.trim() || undefined;
const GENERATED_ID = /^acc-[A-Za-z0-9_-]{8,}$/;
const shortGeneratedId = (id: string) =>
	GENERATED_ID.test(id) && id.length > SHORT_ID_CHARS
		? `${id.slice(0, SHORT_ID_CHARS - 1)}…`
		: id;
const rowKey = (c: Pick<UsageAccountMenuCandidate, "id" | "isSystem">) =>
	c.isSystem ? "default" : `credential:${c.id ?? ""}`;
const primaryLabel = (c: Pick<UsageAccountMenuCandidate, "identity" | "name">) =>
	nonEmpty(c.identity?.email) ?? c.name;

/** Exact equivalent local directory path (never basename alone). */
function normalizeLocalDir(dir: string | undefined): string | undefined {
	if (!dir) return undefined;
	const parts = dir.replace(/\\/g, "/").replace(/\/+$/, "").split("/");
	const resolved: string[] = [];
	for (const part of parts) {
		if (!part || part === ".") continue;
		if (part === ".." && resolved.length > 0 && resolved[resolved.length - 1] !== "..") {
			resolved.pop();
		} else {
			resolved.push(part);
		}
	}
	const prefix = dir.replace(/\\/g, "/").startsWith("/") ? "/" : "";
	return `${prefix}${resolved.join("/")}` || undefined;
}

function confirmedEmail(identity: AccountLoginIdentity | null | undefined): string | undefined {
	return identity?.status === "authenticated" ? nonEmpty(identity.email) : undefined;
}

function hasConflictingEvidence(a: ResolvedCandidate, b: ResolvedCandidate): boolean {
	const genA = nonEmpty(a.credentialGeneration);
	const genB = nonEmpty(b.credentialGeneration);
	if (genA && genB && genA !== genB) return true;
	const idA = nonEmpty(a.providerIdentity);
	const idB = nonEmpty(b.providerIdentity);
	if (idA && idB && idA !== idB) return true;
	const emailA = confirmedEmail(a.identity);
	const emailB = confirmedEmail(b.identity);
	return Boolean(emailA && emailB && norm(emailA) !== norm(emailB));
}

/** Resolve the selected local account profile for one provider: exact ID match
 * first, else unique directory-name alias (`accountOfLoginId`). Ambiguous
 * directory names never pick the first match and return undefined. */
export function resolveSelectedProviderAccount(
	accounts: readonly AccountProfile[],
	provider: Provider,
	activeId: string | undefined,
): AccountProfile | undefined {
	if (activeId === undefined) return undefined;
	return accountOfLoginId(
		accounts.filter((account) => account.provider === provider),
		activeId,
	);
}

/** Collect local candidates, enriching only from fresh cached local registry facts.
 * Ambiguous folder names never borrow a registry profile, and logins signed in
 * after `registryReadAtMs` ignore stale cached provider identity. */
export function collectUsageAccountCandidates({
	provider,
	accounts,
	systemLabel,
	identityFor,
	signedInAtFor,
	registry,
	registryReadAtMs,
}: {
	provider: Provider;
	accounts: readonly AccountProfile[];
	systemLabel: string;
	identityFor: (dir: string | undefined) => AccountLoginIdentity | null | undefined;
	signedInAtFor?: (dir: string | undefined) => number | undefined;
	registry?: BackendLoginRegistry;
	registryReadAtMs?: number;
}): UsageAccountMenuCandidate[] {
	const own = accounts.filter((account) => account.provider === provider);
	const registered = (registry?.profiles ?? []).filter((p) => p.providerId === provider);
	const folderDirs = new Map<string, Set<string>>();
	for (const account of own) {
		const folder = directoryName(account);
		if (!folder) continue;
		const dirs = folderDirs.get(folder) ?? new Set<string>();
		dirs.add(normalizeLocalDir(account.dir) ?? account.dir);
		folderDirs.set(folder, dirs);
	}
	const isStale = (dir: string | undefined) => {
		const signedInAt = signedInAtFor?.(dir);
		return signedInAt !== undefined && (registryReadAtMs === undefined || signedInAt >= registryReadAtMs);
	};

	return [
		{
			id: undefined,
			dir: undefined,
			name: systemLabel,
			account: undefined,
			isSystem: true,
			identity: identityFor(undefined),
			providerIdentity: isStale(undefined) ? undefined : nonEmpty(registry?.defaultProviderIdentity),
		},
		...own.map((account) => {
			const folder = directoryName(account);
			const uniqueFolder = folder && folderDirs.get(folder)?.size === 1 ? folder : undefined;
			const profile =
				registered.find(({ referenceId }) => referenceId === account.id) ??
				(uniqueFolder ? registered.find(({ referenceId }) => referenceId === uniqueFolder) : undefined);
			const stale = isStale(account.dir);
			const generation = stale ? undefined : nonEmpty(profile?.credentialGeneration);
			const reading = generation ? registry?.logins?.get(generation) : undefined;
			return {
				id: account.id,
				dir: account.dir,
				name: account.name,
				account,
				isSystem: false,
				identity: identityFor(account.dir),
				credentialGeneration: generation,
				providerIdentity: stale ? undefined : nonEmpty(reading?.providerIdentity),
			};
		}),
	];
}

/** Collapse aliases of the exact same saved profile (exact normalized local dir
 * or proven credentialGeneration, never basename alone or conflicting evidence). */
function collapseSameProfileAliases(candidates: readonly ResolvedCandidate[]): ResolvedCandidate[] {
	const groups: ResolvedCandidate[][] = [];
	for (const candidate of candidates) {
		if (candidate.isSystem) {
			groups.push([candidate]);
			continue;
		}
		const exactDir = normalizeLocalDir(candidate.dir);
		const generation = nonEmpty(candidate.credentialGeneration);
		const match = groups.find(
			(group) =>
				!group.some((member) => member.isSystem || hasConflictingEvidence(member, candidate)) &&
				group.some(
					(member) =>
						(generation !== undefined && nonEmpty(member.credentialGeneration) === generation) ||
						(exactDir !== undefined && normalizeLocalDir(member.dir) === exactDir),
				),
		);
		if (match) match.push(candidate);
		else groups.push([candidate]);
	}
	return groups.map((group) => group.find((m) => m.selected) ?? group[0]);
}

/** Group different launch sources only on positive `providerIdentity` with no
 * conflicting live evidence; never group signed-out or unknown entries. */
function groupConfirmedLogins(candidates: readonly ResolvedCandidate[]) {
	const groups: ResolvedCandidate[][] = [];
	for (const candidate of candidates) {
		const id = nonEmpty(candidate.providerIdentity);
		const match =
			id && !candidate.confirmedSignedOut
				? groups.find(
						(group) =>
							!group[0].confirmedSignedOut &&
							nonEmpty(group[0].providerIdentity) === id &&
							!group.some((member) => hasConflictingEvidence(member, candidate)),
					)
				: undefined;
		if (match) match.push(candidate);
		else groups.push([candidate]);
	}
	const primary: ResolvedCandidate[] = [];
	const alternates: ResolvedCandidate[] = [];
	const groupedPrimaryKeys = new Set<string>();
	for (const group of groups) {
		const chosen = group.find((m) => m.selected) ?? group.find((m) => !m.isSystem) ?? group[0];
		primary.push(chosen);
		if (group.length > 1) {
			groupedPrimaryKeys.add(rowKey(chosen));
			for (const member of group) if (member !== chosen) alternates.push(member);
		}
	}
	return { primary, alternates, groupedPrimaryKeys };
}

function baseSecondary(c: ResolvedCandidate, label: string, systemLabel: string): string | undefined {
	if (c.isSystem) return norm(systemLabel) === norm(label) ? undefined : systemLabel;
	if (norm(c.name) !== norm(label)) return c.name;
	const folder = c.account && directoryName(c.account);
	if (folder && norm(folder) !== norm(label)) return folder;
	return c.id ? shortGeneratedId(c.id) : undefined;
}

function toMenuRows(
	candidates: readonly ResolvedCandidate[],
	systemLabel: string,
	duplicateLabels: ReadonlySet<string>,
	groupedKeys: ReadonlySet<string>,
	alwaysSecondary = false,
): UsageAccountMenuRow[] {
	const drafts = candidates.map((c) => {
		const label = primaryLabel(c);
		const key = rowKey(c);
		const show = alwaysSecondary || duplicateLabels.has(norm(label)) || groupedKeys.has(key);
		return { c, key, label, secondary: show ? baseSecondary(c, label, systemLabel) : undefined };
	});
	const countPairs = (items: readonly { label: string; secondary?: string }[]) => {
		const counts = new Map<string, number>();
		for (const item of items) {
			if (!item.secondary) continue;
			const pair = `${norm(item.label)}\0${norm(item.secondary)}`;
			counts.set(pair, (counts.get(pair) ?? 0) + 1);
		}
		return counts;
	};
	const initialPairs = countPairs(drafts);
	const qualified = drafts.map((d) => {
		let secondary = d.secondary;
		if (secondary && (initialPairs.get(`${norm(d.label)}\0${norm(secondary)}`) ?? 0) > 1 && !d.c.isSystem) {
			const folder = d.c.account && directoryName(d.c.account);
			const qualifier =
				folder && norm(folder) !== norm(d.c.name) && norm(folder) !== norm(secondary)
					? folder
					: d.c.id
						? shortGeneratedId(d.c.id)
						: undefined;
			if (qualifier) secondary = `${secondary} · ${qualifier}`;
		}
		return { ...d, secondary };
	});
	// If shortened generated IDs or shared folder basenames still collide, keep the full account ID.
	const finalPairs = countPairs(qualified);
	return qualified.map(({ c, key, label, secondary }) => {
		let resolved = secondary;
		if (resolved && (finalPairs.get(`${norm(label)}\0${norm(resolved)}`) ?? 0) > 1 && !c.isSystem && c.id) {
			const base = baseSecondary(c, label, systemLabel);
			resolved = base && norm(base) !== norm(c.id) ? `${base} · ${c.id}` : c.id;
		}
		return {
			id: c.id,
			dir: c.dir,
			name: c.name,
			account: c.account,
			isSystem: c.isSystem,
			label,
			...(resolved ? { secondary: resolved } : {}),
			selected: c.selected,
			confirmedSignedOut: c.confirmedSignedOut,
			key,
		};
	});
}

export function buildUsageAccountMenu({
	candidates,
	activeId,
	systemLabel,
}: {
	candidates: readonly UsageAccountMenuCandidate[];
	activeId: string | undefined;
	systemLabel: string;
}): UsageAccountMenuModel {
	const saved = candidates.flatMap((c) => (c.account ? [c.account] : []));
	const matchedActiveId =
		activeId === undefined ? undefined : accountOfLoginId(saved, activeId)?.id;

	const resolved: ResolvedCandidate[] = candidates.map((c) => ({
		...c,
		selected: matchedActiveId === undefined ? c.isSystem : c.id === matchedActiveId,
		confirmedSignedOut: c.identity?.status === "unauthenticated",
	}));

	const { primary, alternates, groupedPrimaryKeys } = groupConfirmedLogins(
		collapseSameProfileAliases(resolved),
	);

	const labelCounts = new Map<string, number>();
	for (const c of primary) {
		const key = norm(primaryLabel(c));
		labelCounts.set(key, (labelCounts.get(key) ?? 0) + 1);
	}
	const duplicateLabels = new Set(
		[...labelCounts.entries()].filter(([, n]) => n > 1).map(([k]) => k),
	);

	const selectable = toMenuRows(
		primary.filter((c) => !c.confirmedSignedOut),
		systemLabel,
		duplicateLabels,
		groupedPrimaryKeys,
	);
	const signedOut = toMenuRows(
		primary.filter((c) => c.confirmedSignedOut),
		systemLabel,
		duplicateLabels,
		groupedPrimaryKeys,
	);
	const alternateSources = toMenuRows(alternates, systemLabel, duplicateLabels, groupedPrimaryKeys, true);

	const activeRow =
		selectable.find((r) => r.selected) ??
		signedOut.find((r) => r.selected) ??
		selectable[0] ??
		signedOut[0];

	return {
		selectable,
		alternateSources,
		signedOut,
		activeTrigger: activeRow
			? { label: activeRow.label, ...(activeRow.secondary ? { secondary: activeRow.secondary } : {}) }
			: { label: systemLabel },
		hasChoices: selectable.length + alternateSources.length + signedOut.length > 1,
		radioValue: activeRow && !activeRow.confirmedSignedOut ? activeRow.key : "",
	};
}
