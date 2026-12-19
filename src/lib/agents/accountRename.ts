import { providerAccountDirectoryName } from "@/lib/agents/providers";
import {
	dureBackendCapabilityMissing,
	dureBackendRefused,
	dureBackendUnreachable,
} from "@/lib/ipc/dureBackend";
import {
	ACCOUNT_NAME_CAPABILITY,
	registerDureProviderCredentialProfile,
	renameDureProviderCredentialProfile,
	supportsDureProviderCredentialSpawn,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { useStore } from "@/store";

/** What became of a rename: done, refused because another account of the
 * provider has the name, or not saved. */
type AccountRenameOutcome = "renamed" | "taken" | "failed";

const NAME_TAKEN = "provider_credential_profile_name_taken";

/** Whether another account of the provider has the name, in any case, as
 * the backend compares them. */
function nameTaken(id: string, name: string): boolean {
	const { accounts } = useStore.getState();
	const account = accounts.find((entry) => entry.id === id);
	const key = name.toLowerCase();
	return accounts.some(
		(other) =>
			other.id !== id &&
			other.provider === account?.provider &&
			other.name.trim().toLowerCase() === key,
	);
}

/**
 * Renames one of this computer's accounts where its name is kept (#2659): on
 * this computer's backend, which registers the account's login first, so
 * the CLI and the phone show the new name and `--account` takes it. A login
 * the backend does not register, or a backend that keeps no names, keeps it
 * in the app alone, as before. A name another account of the provider has
 * is refused, and so is a rename the backend did not save: the account then
 * keeps its name rather than one the next sync would take back.
 */
export async function renameAccount(
	id: string,
	requested: string,
): Promise<AccountRenameOutcome> {
	const name = requested.trim();
	const account = useStore.getState().accounts.find((entry) => entry.id === id);
	if (!account || !name || name === account.name) return "renamed";
	if (nameTaken(id, name)) return "taken";
	const renameInApp = () => {
		useStore.getState().renameAccount(id, name);
		return "renamed" as const;
	};
	if (!supportsDureProviderCredentialSpawn(account.provider)) return renameInApp();
	try {
		await registerDureProviderCredentialProfile({
			providerId: account.provider,
			referenceId: account.id,
			profileDirectoryName: providerAccountDirectoryName(account),
		});
	} catch (error) {
		return dureBackendUnreachable(error) ? "failed" : renameInApp();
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
