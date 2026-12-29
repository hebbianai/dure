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
	if (place.kind !== "project") return { kind: "unrestricted" };
	const map = offer?.projectAccounts;
	if (!map || typeof map !== "object" || Array.isArray(map)) {
		return { kind: "unrestricted" };
	}
	const raw: unknown = (map as Record<string, unknown>)[place.projectId];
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
 * Computes any account adjustment required when a restricted project's set
 * excludes `"Inherited"` (when `draft.executionProfile` is unset) or excludes
 * the currently selected `draft.executionProfile`. Returns undefined when the
 * draft already fits or the offer has not loaded accounts yet.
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
	if (state.kind !== "restricted") return undefined;
	const currentAllowed =
		draft.executionProfile === undefined
			? inheritedAllowed
			: state.allowed.has(profileAccountId(draft.executionProfile));
	if (currentAllowed) return undefined;
	const picked = pickAllowedAccount(accounts);
	if (picked) {
		return { executionProfile: picked.executionProfile };
	}
	return draft.executionProfile !== undefined
		? { executionProfile: undefined }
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
		return t("new.projectAccounts.noAccount", {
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
		return t("new.projectAccounts.onlyThese", { project });
	}
	return projectAccountsStartBlock(draft, offer, providerId, computer, project);
}

/** Draft patch when picking a project in the Place sheet, reconciling the
 * selected account against the new project's allowed accounts. */
export function projectPlaceSelection(
	draft: NewDraft,
	project: { readonly projectId: string; readonly name: string },
	offer: NewOffer | undefined,
): { readonly change: Partial<NewDraft>; readonly reload: boolean } {
	const place: NewPlace = { kind: "project", projectId: project.projectId };
	const adjusted = reconcileDraftAccount(
		{ ...draft, place, placeLabel: project.name },
		offer,
	);
	return {
		change: { place, placeLabel: project.name, ...(adjusted ?? {}) },
		reload: Boolean(adjusted),
	};
}
