import { useEffect, useState } from "react";
import { accountProviders } from "@/lib/agents/providers";
import { accountNameSync } from "@/lib/agents/registeredLoginAccounts";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import { renameDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { appHomeInfo } from "@/lib/ipc/hmux";
import { useStore } from "@/store";
import type { Provider } from "@/types";

/** Takes the names this computer's backend keeps for its logins into the
 * app's accounts, and hands an account's name over once when the backend
 * registered its login without one (#2659), so a name given in the app
 * before the backend kept names is kept. A name another login already has
 * stays the account's in the app alone until it is renamed. An account
 * renamed while the registry was read (`namesAtRead`) keeps its new name. */
function syncAccountNames(
	profileId: string,
	provider: Provider,
	snapshot: RecoverySettingsSnapshot,
	namesAtRead: ReadonlyMap<string, string>,
) {
	if (!snapshot.names) return;
	const accounts = useStore.getState().accounts;
	const { adopt, handOver } = accountNameSync({
		provider,
		profiles: snapshot.profiles,
		names: snapshot.names,
		accounts,
	});
	for (const { id, name } of accounts)
		if (namesAtRead.get(id) !== name) adopt.delete(id);
	if (adopt.size) useStore.getState().nameAccounts(adopt);
	for (const { account, referenceId } of handOver)
		void renameDureProviderCredentialProfile(
			{ providerId: provider, referenceId, name: account.name },
			{ profileId },
		).catch(() => {});
}

/**
 * Reads each account provider's registry on this computer's backend, where
 * the app registers its accounts, and adds the logins the app's account list
 * lacks: those registered from the CLI. Accounts take the names the backend
 * keeps (`syncAccountNames`). Returns the snapshots read; a
 * provider the backend cannot answer for is left out, and every one when
 * there is no local backend.
 */
export async function syncRegisteredAccounts(): Promise<
	RecoverySettingsSnapshot[]
> {
	const local = (await listDureBackendProfiles()).find(
		(profile) => profile.kind === "local",
	);
	if (!local) return [];
	const providers = accountProviders();
	const namesAtRead = new Map(
		useStore.getState().accounts.map(({ id, name }) => [id, name]),
	);
	const [read, home] = await Promise.all([
		// A client fences its reads to answer in order. Each provider's
		// registry is its own read, so one answering after another's must
		// not be refused as stale: each gets its own client.
		Promise.all(
			providers.map((provider) =>
				createAccountRecoveryClient(local.id)
					.get(provider)
					.catch(() => undefined),
			),
		),
		appHomeInfo(),
	]);
	const accountsRoot = `${home.appRoot}/accounts`;
	const snapshots: RecoverySettingsSnapshot[] = [];
	read.forEach((snapshot, index) => {
		if (!snapshot) return;
		snapshots.push(snapshot);
		useStore.getState().addRegisteredLogins({
			providerId: providers[index],
			profiles: snapshot.profiles,
			policy: snapshot.policy,
			names: snapshot.names,
			accountsRoot,
		});
		syncAccountNames(local.id, providers[index], snapshot, namesAtRead);
	});
	return snapshots;
}

/** Syncs the registered accounts each time `active` turns on, so a login
 * registered from the CLI shows the next time an account list opens.
 * Returns the latest snapshots, undefined until the first read. */
export function useRegisteredAccountSync(
	active = true,
): readonly RecoverySettingsSnapshot[] | undefined {
	const [snapshots, setSnapshots] = useState<RecoverySettingsSnapshot[]>();
	useEffect(() => {
		if (!active) return;
		let current = true;
		void syncRegisteredAccounts().then(
			(next) => {
				if (current) setSnapshots(next);
			},
			() => {},
		);
		return () => {
			current = false;
		};
	}, [active]);
	return snapshots;
}
