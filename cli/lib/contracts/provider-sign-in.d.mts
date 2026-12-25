/** One sign-in as its backend reports it, holding only what may be shown. */
export interface ProviderSignInV1 {
	/** Names this start in every later request; absent on one refused before
	 * its provider ran. */
	readonly signInId?: string;
	readonly providerId: string;
	readonly profileDirectoryName: string;
	/** Advances with every change a client could show. */
	readonly revision: number;
	readonly stage: "starting" | "waiting_for_person" | "signed_in" | "failed";
	readonly url?: string;
	/** The one-time code the person enters on the page. */
	readonly code?: string;
	/** The provider waits for the code its page shows after sign-in. */
	readonly asksForCode: boolean;
	/** The provider's last line after the latest answer. */
	readonly notice?: string;
	readonly expiresAtMs: number;
	readonly failure?: { readonly code: string; readonly message?: string };
	/** The account ID the folder already had when the sign-in started. */
	readonly registeredAs?: string;
}
export const SIGN_IN_ID: RegExp;
export function validProfileDirectory(providerId: string, directory: unknown): boolean;
export function validSignInName(name: unknown): boolean;
export function validSignIn(
	result: unknown,
	target: { providerId: string; directory?: string; signInId?: string },
): ProviderSignInV1 | null;
export function validAnswer(code: unknown): boolean;
