/** Pure per-project allowed account helpers for phone New (#4643). */
import { PROVIDER_IDS, PROVIDERS } from "../../cli/lib/contracts/provider-catalog.mjs";
import { t } from "./i18n";
import type { NewDraft, NewInput, NewOffer, NewPlace } from "./newAgent";

type ResolvedProjectAccountsOffer =
	| { readonly kind: "unrestricted" }
	| { readonly kind: "unreadable" }
	| { readonly kind: "restricted"; readonly allowed: ReadonlySet<string> };

type OfferAccount = NewOffer["accounts"][number];
type ExecutionProfile = NonNullable<NewInput["executionProfile"]>;

/** Maps an execution profile to the account key used in `offer.projectAccounts`. */
function profileAccountId(profile: ExecutionProfile | undefined): string {
	return !profile || profile.kind === "provider_default"
		? "default"
		: profile.reference_id;
}

/**
 * Reads the computer's per-project account-set summary for `place`.
 * Absent `projectAccounts` (older computer) or any unknown/malformed value
 * resolves to `unrestricted` so an unfamiliar value never hides an account.
 */
function parseProjectAccountsOffer(
	offer: NewOffer | undefined,
	place: NewPlace,
): ResolvedProjectAccountsOffer {
	// The empty key covers starts whose project is not yet known.
	const projectId = place.kind === "project" ? place.projectId : "";
	const map = offer?.projectAccounts;
	if (!map || typeof map !== "object" || Array.isArray(map)) {
		return { kind: "unrestricted" };
	}
	const raw: unknown = (map as Record<string, unknown>)[projectId];
	if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
		return { kind: "unrestricted" };
	}
	const entry = raw as Record<string, unknown>;
	if (entry.unreadable === true) {
		return { kind: "unreadable" };
	}
	if (Array.isArray(entry.allowed)) {
		const allowed = new Set<string>();
		for (const item of entry.allowed) {
			if (typeof item === "string" && item.trim().length > 0) {
				allowed.add(item);
			}
		}
		return { kind: "restricted", allowed };
	}
	return { kind: "unrestricted" };
}

/** Filters `offer.accounts` and `"Inherited"` for `place`. */
export function filterOfferAccounts(
	offer: NewOffer | undefined,
	place: NewPlace,
): {
	readonly state: ResolvedProjectAccountsOffer;
	readonly accounts: readonly OfferAccount[];
	readonly inheritedAllowed: boolean;
} {
	const state = parseProjectAccountsOffer(offer, place);
	if (state.kind === "unrestricted") {
		return {
			state,
			accounts: offer?.accounts ?? [],
			inheritedAllowed: true,
		};
	}
	if (state.kind === "unreadable") {
		return {
			state,
			accounts: [],
			inheritedAllowed: false,
		};
	}
	const accounts = (offer?.accounts ?? []).filter((account) =>
		state.allowed.has(profileAccountId(account.executionProfile)),
	);
	const inheritedId = profileAccountId(offer?.defaults.executionProfile);
	return {
		state,
		accounts,
		inheritedAllowed: state.allowed.has(inheritedId),
	};
}

/** Picks the first allowed account that is signed in and has room, else the
 * first allowed account, else undefined when none is allowed. */
function pickAllowedAccount(
	accounts: readonly OfferAccount[],
): OfferAccount | undefined {
	return (
		accounts.find(
			(account) =>
				account.availability !== "signed_out" &&
				account.availability !== "limit_reached",
		) ?? accounts[0]
	);
}

/**
 * Computes any account adjustment required when:
 * - Dure auto-picked `draft.executionProfile` (`draft.autoAccount === true`)
 *   and the current place now allows `"Inherited"` (unrestricted project,
 *   No project, folder, or a restricted set that includes `"Inherited"`):
 *   returns to `"Inherited"` so a client account never follows the person.
 * - A restricted project's set excludes `"Inherited"` or excludes the
 *   currently selected `draft.executionProfile`: picks the first allowed
 *   signed-in account with room and marks `autoAccount: true`.
 * An account the person explicitly chose (`!draft.autoAccount`) stays while
 * the new place allows it.
 */
export function reconcileDraftAccount(
	draft: NewDraft,
	offer: NewOffer | undefined,
): Partial<NewDraft> | undefined {
	if (!offer || offer.accounts.length === 0) return undefined;
	const { state, accounts, inheritedAllowed } = filterOfferAccounts(
		offer,
		draft.place,
	);
	if (draft.autoAccount) {
		if (inheritedAllowed) {
			return { executionProfile: undefined, autoAccount: undefined };
		}
		if (state.kind !== "restricted") {
			return { executionProfile: undefined, autoAccount: undefined };
		}
		if (
			draft.executionProfile !== undefined &&
			state.allowed.has(profileAccountId(draft.executionProfile))
		) {
			return undefined;
		}
		const picked = pickAllowedAccount(accounts);
		return picked
			? { executionProfile: picked.executionProfile, autoAccount: true }
			: { executionProfile: undefined, autoAccount: undefined };
	}
	if (state.kind !== "restricted") return undefined;
	const currentAllowed =
		draft.executionProfile === undefined
			? inheritedAllowed
			: state.allowed.has(profileAccountId(draft.executionProfile));
	if (currentAllowed) return undefined;
	const picked = pickAllowedAccount(accounts);
	if (picked) {
		return { executionProfile: picked.executionProfile, autoAccount: true };
	}
	return draft.executionProfile !== undefined
		? { executionProfile: undefined, autoAccount: undefined }
		: undefined;
}

/** Human provider display name for copy, preferring the canonical catalog label. */
function providerDisplayName(
	offer: NewOffer | undefined,
	providerId: string | undefined,
): string {
	if (!providerId) return "";
	const known = PROVIDER_IDS.find((id) => id === providerId);
	if (known) return PROVIDERS[known].label;
	return (
		offer?.providers.find((provider) => provider.providerId === providerId)
			?.label ?? providerId
	);
}

function keepNote(draft: NewDraft, offer: NewOffer | undefined) {
	const id = draft.place.kind === "project" ? draft.place.projectId : "";
	const entries = offer?.projectAccounts?.[id]?.keptAccounts;
	if (!Array.isArray(entries)) return undefined;
	const entry = entries.find(
		(item) =>
			typeof item?.accountId === "string" &&
			Array.isArray(item.keptFor) &&
			item.keptFor.length > 0 &&
			item.keptFor.every((name) => typeof name === "string"),
	);
	if (!entry) return undefined;
	const account = offer?.accounts.find(
		(a) => profileAccountId(a.executionProfile) === entry.accountId,
	);
	const names = entry.keptFor.map(
		(projectId) =>
			offer?.projects.find((p) => p.projectId === projectId)?.name ?? projectId,
	);
	return t("account.keptFor", {
		account:
			account?.label ??
			(entry.accountId === "default" ? t("account.default") : entry.accountId),
		projects: names.join(", "),
	});
}

/**
 * Returns the localized message blocking Start when the chosen project's
 * account record is unreadable or allows no account for the chosen provider,
 * else undefined.
 */
export function projectAccountsStartBlock(
	draft: NewDraft,
	offer: NewOffer | undefined,
	providerId: string | undefined,
	computer: string,
	project: string,
): string | undefined {
	if (!offer || !computer) return undefined;
	const { state, accounts } = filterOfferAccounts(offer, draft.place);
	if (state.kind === "unreadable") {
		return t("new.projectAccounts.unreadable", { computer, project });
	}
	if (
		state.kind === "restricted" &&
		offer.accounts.length > 0 &&
		accounts.length === 0 &&
		providerId
	) {
		return keepNote(draft, offer) ?? t("new.projectAccounts.noAccount", {
			project,
			provider: providerDisplayName(offer, providerId),
			computer,
		});
	}
	return undefined;
}

/** Quiet note shown below the Account sheet's choices when the project
 * restricts or blocks accounts for the chosen provider. */
export function accountSheetNote(
	draft: NewDraft,
	offer: NewOffer | undefined,
	providerId: string | undefined,
	computer: string,
	project: string,
): string | undefined {
	const filtered = filterOfferAccounts(offer, draft.place);
	if (filtered.state.kind === "restricted" && filtered.accounts.length > 0) {
		return (
			keepNote(draft, offer) ?? t("new.projectAccounts.onlyThese", { project })
		);
	}
	return projectAccountsStartBlock(draft, offer, providerId, computer, project);
}

/** Draft patch when picking a project, "No project", or a folder, reconciling
 * the account against the destination place (returning an auto-picked account
 * to Inherited when allowed). */
export function placeSelectionPatch(
	draft: NewDraft,
	place: NewPlace,
	placeLabel: string | undefined,
	offer: NewOffer | undefined,
): { readonly change: Partial<NewDraft>; readonly reload: boolean } {
	const adjusted = reconcileDraftAccount(
		{ ...draft, place, ...(placeLabel !== undefined ? { placeLabel } : {}) },
		offer,
	);
	return {
		change: {
			place,
			...(placeLabel !== undefined ? { placeLabel } : {}),
			...(adjusted ?? {}),
		},
		reload: Boolean(adjusted),
	};
}
