import { useEffect, useState } from "react";
import { accountsWithoutAgentRuns } from "@/lib/agents/accountAgentRuns";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import type { AccountProfile } from "@/types";

const NONE: ReadonlySet<string> = new Set();

/** The app accounts no Agent ran on through Dure yet, read from this
 * computer's backend, where the app registers its accounts. */
async function readAccountsWithoutAgentRuns(
	accounts: readonly AccountProfile[],
): Promise<ReadonlySet<string>> {
	const local = (await listDureBackendProfiles()).find(
		(profile) => profile.kind === "local",
	);
	if (!local) return NONE;
	const client = createAccountRecoveryClient(local.id);
	const providers = [...new Set(accounts.map((account) => account.provider))];
	const named = await Promise.all(
		providers.map((provider) =>
			client.get(provider).then(
				(snapshot) =>
					accountsWithoutAgentRuns(
						snapshot.agentRan,
						accounts.filter((account) => account.provider === provider),
					),
				// A provider the backend cannot answer for names none.
				() => [],
			),
		),
	);
	return new Set(named.flat());
}

/** The app accounts no Agent ran on through Dure yet: a new session on one
 * may open on its provider's one-time notices, which wait for a person.
 * Empty while it loads and whenever the backend cannot say. */
export function useAccountsWithoutAgentRuns(
	accounts: readonly AccountProfile[],
): ReadonlySet<string> {
	const [ids, setIds] = useState(NONE);
	useEffect(() => {
		let current = true;
		void readAccountsWithoutAgentRuns(accounts).then(
			(next) => {
				if (current) setIds(next);
			},
			() => {},
		);
		return () => {
			current = false;
		};
	}, [accounts]);
	return ids;
}
