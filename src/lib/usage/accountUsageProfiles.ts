import type { AccountUsageProfileInput } from "@/lib/ipc";
import type { AccountProfile } from "@/types";

/** Providers whose accounts the app's periodic account usage check reads. */
export const CHECKED_PROVIDERS = ["codex", "claude", "antigravity"] as const;
type CheckedProvider = (typeof CHECKED_PROVIDERS)[number];

/** Providers whose default login the check never reads. Antigravity's is in
 * the person's keychain, which Dure never has agy use, so only Dure's own
 * Antigravity accounts get a usage line. */
const DURE_ACCOUNTS_ONLY: ReadonlySet<CheckedProvider> = new Set(["antigravity"]);

/** Whether the check reads the provider's default login, outside any Dure
 * account; a provider it does not check reads none. */
export function readsDefaultLogin(provider: string): boolean {
	return isCheckedProvider(provider) && !DURE_ACCOUNTS_ONLY.has(provider);
}

export function isCheckedProvider(value: string): value is CheckedProvider {
	return (CHECKED_PROVIDERS as readonly string[]).includes(value);
}

/** The check's account catalog: each checked provider's default login,
 * where it is read, and its registered accounts. Credential contents are
 * never sent. */
export function accountUsageProfiles(
	accounts: readonly AccountProfile[],
): AccountUsageProfileInput[] {
	return CHECKED_PROVIDERS.flatMap((providerId) => [
		...(DURE_ACCOUNTS_ONLY.has(providerId)
			? []
			: [{ providerId, credentialId: null, directory: null }]),
		...accounts
			.filter((account) => account.provider === providerId)
			.map((account) => ({
				providerId,
				credentialId: account.id,
				directory: account.dir,
			})),
	]);
}
