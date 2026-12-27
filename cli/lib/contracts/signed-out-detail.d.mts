export type SignedOutObservation =
	| "login_refused"
	| "login_expired"
	| "not_signed_in"
	| "no_stored_login";

export interface SignedOutDetail {
	readonly sinceMs: number | null;
	readonly lastSeen: SignedOutObservation | null;
}

export const SIGNED_OUT_OBSERVATION_PRIORITY: Readonly<
	Record<SignedOutObservation, number>
>;
export const CHECK_ERROR_SIGNED_OUT: Readonly<
	Record<string, SignedOutObservation>
>;

export function parseSignedOutObservation(
	value: unknown,
): SignedOutObservation | null;
export function parseSignedOutDetail(value: unknown): SignedOutDetail | null;
export function signedOutFromCheckError(
	error: string | null | undefined,
	checkedAtMs: number | null | undefined,
): SignedOutDetail | null;
export function mergeSignedOutDetails(
	...details: readonly (SignedOutDetail | null | undefined)[]
): SignedOutDetail | null;
export function hasSignedOutContext(
	detail: SignedOutDetail | null | undefined,
): boolean;
export function signedOutProviderDisplayName(
	provider: string | null | undefined,
	fallback?: string,
): string;
export function formatSignedOutTime(
	sinceMs: number,
	locale: string,
	nowMs?: number,
): string;
export function formatSignedOutRow(
	detail: SignedOutDetail | null | undefined,
	nowMs?: number,
): string;
export function formatSignedOutNote(
	detail: SignedOutDetail | null | undefined,
	providerId?: string | null,
): string | null;
