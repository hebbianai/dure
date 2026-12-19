import { useEffect, useState } from "react";
import { accountProviders } from "@/lib/agents/providers";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import { appHomeInfo } from "@/lib/ipc/hmux";
import { useStore } from "@/store";

/** Whether a read also asks the backend to observe each login on this
 * computer, which only a screen that shows the readings asks for. */
interface SyncOptions {
	observeLogins?: boolean;
}

/**
 * Reads each account provider's registry on this computer's backend, where
 * the app registers its accounts, and adds the logins the app's account list
 * lacks: those registered from the CLI. Returns the snapshots read; a
 * provider the backend cannot answer for is left out, and every one when
 * there is no local backend.
 */
export async function syncRegisteredAccounts({
	observeLogins = false,
}: SyncOptions = {}): Promise<RecoverySettingsSnapshot[]> {
	const local = (await listDureBackendProfiles()).find(
		(profile) => profile.kind === "local",
	);
	if (!local) return [];
	const providers = accountProviders();
	const [read, home] = await Promise.all([
		// A client fences its reads to answer in order. Each provider's
		// registry is its own read, so one answering after another's must
		// not be refused as stale: each gets its own client.
		Promise.all(
			providers.map((provider) =>
				createAccountRecoveryClient(local.id)
					.get(provider, undefined, { observeLogins })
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
			accountsRoot,
		});
	});
	return snapshots;
}

/** Syncs the registered accounts each time `active` turns on, so a login
 * registered from the CLI shows the next time an account list opens.
 * Returns the latest snapshots, undefined until the first read. */
export function useRegisteredAccountSync(
	active = true,
	{ observeLogins = false }: SyncOptions = {},
): readonly RecoverySettingsSnapshot[] | undefined {
	const [snapshots, setSnapshots] = useState<RecoverySettingsSnapshot[]>();
	useEffect(() => {
		if (!active) return;
		let current = true;
		void syncRegisteredAccounts({ observeLogins }).then(
			(next) => {
				if (current) setSnapshots(next);
			},
			() => {},
		);
		return () => {
			current = false;
		};
	}, [active, observeLogins]);
	return snapshots;
}
