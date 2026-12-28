/**
 * Localized signed-out status formatting for desktop and phone surfaces,
 * backed by the single shared contract in `cli/lib/contracts/signed-out-detail.mjs`.
 */

import { daysBefore } from "@/lib/ui/clockMoment";
import {
	formatLoginExpiryDate,
	formatSignedOutTime,
	hasSignedOutContext,
	isLoginExpiringSoon,
	mergeSignedOutDetails,
	parseLoginExpiresAtMs,
	parseSignedOutDetail,
	SIGN_IN_EXPIRES_SOON_MS,
	type SignedOutDetail,
	type SignedOutObservation,
	signedOutFromCheckError,
	signedOutProviderDisplayName,
} from "../../../cli/lib/contracts/signed-out-detail.mjs";

export {
	hasSignedOutContext,
	isLoginExpiringSoon,
	mergeSignedOutDetails,
	parseLoginExpiresAtMs,
	parseSignedOutDetail,
	SIGN_IN_EXPIRES_SOON_MS,
	type SignedOutDetail,
	type SignedOutObservation,
	signedOutFromCheckError,
};

const OBSERVATION_COPY_KEY = {
	login_refused: "agents.status.signedOut.loginRefused",
	login_expired: "agents.status.signedOut.loginExpired",
	not_signed_in: "agents.status.signedOut.notSignedIn",
	no_stored_login: "agents.status.signedOut.noStoredLogin",
} as const satisfies Record<SignedOutObservation, string>;

export type SignedOutTranslate = (
	key: string,
	vars?: Record<string, string>,
) => string;

/** Maps a provider ID to the concise display name used in signed-out sentences. */
function signedOutProviderName(
	provider: string | null | undefined,
	translate: SignedOutTranslate,
): string {
	return signedOutProviderDisplayName(
		provider,
		translate("agents.status.signedOut.providerFallback"),
	);
}

/**
 * Formats a signed-out account status line, e.g.:
 * - "Signed out since 10:41 PM. Claude refused the sign-in."
 * - "Signed out since 10:41 PM."
 * - "Signed out. No sign-in stored."
 * - "Signed out"
 */
export function formatSignedOutDetail(
	detail: SignedOutDetail | null | undefined,
	{
		provider,
		locale,
		nowMs = Date.now(),
		translate,
	}: {
		provider?: string | null;
		locale: string;
		nowMs?: number;
		translate: SignedOutTranslate;
	},
): string {
	const sinceMs = detail?.sinceMs ?? null;
	const lastSeen = detail?.lastSeen ?? null;
	const time =
		sinceMs !== null ? formatSignedOutTime(sinceMs, locale, nowMs) : null;
	const observation =
		lastSeen !== null
			? translate(OBSERVATION_COPY_KEY[lastSeen], {
					provider: signedOutProviderName(provider, translate),
				})
			: null;
	if (time && observation) {
		return translate("agents.status.signedOutSinceDetail", {
			time,
			detail: observation,
		});
	}
	if (time) {
		return translate("agents.status.signedOutSince", { time });
	}
	if (observation) {
		return translate("agents.status.signedOutDetail", {
			detail: observation,
		});
	}
	return translate("agents.status.signedOut");
}

/**
 * Formats an upcoming sign-in end date once within a week (e.g. "Sign-in ends
 * today", "Sign-in ends tomorrow", or "Sign-in ends January 3"), or null when
 * absent, past, or more than a week away.
 */
export function formatLoginExpiry(
	expiresAtMs: number | null | undefined,
	{
		locale,
		nowMs = Date.now(),
		translate,
	}: {
		locale: string;
		nowMs?: number;
		translate: SignedOutTranslate;
	},
): string | null {
	if (!isLoginExpiringSoon(expiresAtMs, nowMs) || expiresAtMs == null) {
		return null;
	}
	const days = daysBefore(expiresAtMs, nowMs);
	if (days === 0) return translate("agents.status.signInEndsToday");
	if (days === -1) return translate("agents.status.signInEndsTomorrow");
	return translate("agents.status.signInEnds", {
		date: formatLoginExpiryDate(expiresAtMs, locale),
	});
}

/**
 * Formats just the day an upcoming sign-in ends ("today", "tomorrow", or
 * "December 31") for bundled rows where the heading already states that
 * sign-ins are ending, along with whether it ends today.
 */
export function formatLoginExpiryDay(
	expiresAtMs: number | null | undefined,
	{
		locale,
		nowMs = Date.now(),
		translate,
	}: {
		locale: string;
		nowMs?: number;
		translate: SignedOutTranslate;
	},
): { readonly label: string; readonly isToday: boolean } | null {
	if (!isLoginExpiringSoon(expiresAtMs, nowMs) || expiresAtMs == null) {
		return null;
	}
	const days = daysBefore(expiresAtMs, nowMs);
	if (days === 0) {
		return { label: translate("agents.signInExpiryNotice.today"), isToday: true };
	}
	if (days === -1) {
		return { label: translate("agents.signInExpiryNotice.tomorrow"), isToday: false };
	}
	return { label: formatLoginExpiryDate(expiresAtMs, locale), isToday: false };
}
