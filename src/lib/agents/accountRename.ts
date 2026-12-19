import { providerAccountDirectoryName } from "@/lib/agents/providers";
import { loginLeavesWithAccount } from "@/lib/agents/registeredLoginAccounts";
import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import {
	DureBackendRequestError,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import {
	ACCOUNT_NAME_CAPABILITY,
	clearDureProviderCredentialProfileName,
	renameDureProviderCredentialProfile,
} from "@/lib/ipc/dureAccountNames";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

/** What became of a rename: done, refused because another account of the
 * provider has the name, or not saved. */
type AccountRenameOutcome = "renamed" | "taken" | "failed";

const NAME_TAKEN = "provider_credential_profile_name_taken";

/** Whether another of this computer's accounts of `provider` has the name,
 * in any case, as the backend compares them. */
export function accountNameTaken(
	provider: Provider,
	name: string,
	exceptId?: string,
): boolean {
	const key = name.trim().toLowerCase();
	return useStore
		.getState()
		.accounts.some(
			(other) =>
				other.id !== exceptId &&
				other.provider === provider &&
				other.name.trim().toLowerCase() === key,
		);
}

/** What a person reads when a name was refused: another account of the
 * provider has it, or the backend did not save it. */
export function accountNameRefusal(
	provider: Provider,
	name: string,
	outcome: Exclude<AccountRenameOutcome, "renamed">,
): string {
	return outcome === "taken"
		? t("settings.accounts.nameTaken", { provider: PROVIDERS[provider].label, name })
		: t("settings.accounts.renameFailed");
}

/** The backend will never register the login: it refused it for good, or
 * its folder is not one a backend registers. A failure it may get past
 * (no answer, a busy queue, a restart) is not. */
function unregistrable(error: unknown): boolean {
	if (!(error instanceof DureBackendRequestError)) return true;
	const { failure } = error;
	return (
		failure.kind === "contract" ||
		(failure.kind === "operation" && failure.disposition === "terminal")
	);
}

/**
 * Renames one of this computer's accounts where its name is kept (#2659): on
 * this computer's backend, which registers the account's login first, so
 * the CLI and the phone show the new name and `--account` takes it. A login
 * the backend will never register, or a backend that keeps no names, keeps
 * it in the app alone, as before; the sync then has no name to take back. A
 * name another account of the provider has is refused, and so is a rename
 * the backend did not save: the account then keeps its name rather than one
 * the next sync would take back.
 */
export async function renameAccount(
	id: string,
	requested: string,
): Promise<AccountRenameOutcome> {
	const name = requested.trim();
	const account = useStore.getState().accounts.find((entry) => entry.id === id);
	if (!account || !name || name === account.name) return "renamed";
	if (accountNameTaken(account.provider, name, id)) return "taken";
	const renameInApp = () => {
		useStore.getState().renameAccount(id, name);
		return "renamed" as const;
	};
	try {
		await registerDureProviderCredentialProfile({
			providerId: account.provider,
			referenceId: account.id,
			profileDirectoryName: providerAccountDirectoryName(account),
		});
	} catch (error) {
		return unregistrable(error) ? renameInApp() : "failed";
	}
	try {
		const kept = await renameDureProviderCredentialProfile({
			providerId: account.provider,
			referenceId: account.id,
			name,
		});
		useStore.getState().renameAccount(id, kept);
		return "renamed";
	} catch (error) {
		if (dureBackendRefused(error, NAME_TAKEN)) return "taken";
		return dureBackendCapabilityMissing(error, ACCOUNT_NAME_CAPABILITY)
			? renameInApp()
			: "failed";
	}
}

/**
 * Forgets the name this computer's backend keeps for an account the app no
 * longer lists (#2659): `--account NAME` then selects nothing, and another
 * account of the provider may take the name. The login stays registered and
 * its folder stays. A login the next sync lists again under another ID keeps
 * its name (`snapshots`, the registry last read). A provider whose accounts
 * sign in through Dure removes the registration with the folder, and the
 * name with it. Best effort: a backend that never registered the account,
 * keeps no names or did not answer keeps what it had.
 */
export async function forgetAccountName(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots?: readonly { providerId: string; profiles: readonly RecoveryProfile[] }[],
): Promise<void> {
	if (PROVIDERS[account.provider].accountsThroughDure) return;
	if (!loginLeavesWithAccount(account, snapshots)) return;
	await clearDureProviderCredentialProfileName({
		providerId: account.provider,
		referenceId: account.id,
	}).catch(() => {});
}
