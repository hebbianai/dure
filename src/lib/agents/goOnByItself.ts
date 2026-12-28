import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import {
	knownBackendLogins,
	publishRecoverySettings,
} from "@/lib/agents/backendLoginRegistry";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import type { Provider } from "@/types";

/** Lets `from`'s Chat agents on one backend go on with `login`'s provider by
 * themselves at a limit (#2857), beside whatever its recovery settings say
 * now. */
export async function allowGoingOn(
	backendProfileId: string,
	from: Provider,
	login: RecoveryProfile,
): Promise<void> {
	const client = createAccountRecoveryClient(backendProfileId);
	const now = await client.get(from);
	const { policy } = now;
	const goOnWith = now.goOnWith ?? [];
	// Onto what the window holds by then: a menu may read the logins meanwhile.
	const publish = (next: Pick<typeof now, "policy" | "goOnWith">) => {
		const known = knownBackendLogins(backendProfileId, from);
		if (known) publishRecoverySettings(from, known, { ...known, ...next });
	};
	// Another window may have allowed it since.
	if (
		goOnWith.some((account) => account.profile.providerId === login.providerId)
	) {
		publish({ policy, goOnWith });
		return;
	}
	const names = knownBackendLogins(
		backendProfileId,
		login.providerId as Provider,
	)?.names;
	const next = [
		...goOnWith,
		{
			profile: login,
			name: names?.get(login.credentialGeneration) ?? login.referenceId,
		},
	];
	const saved = await client.put(
		{
			providerId: from,
			expectedRevision: policy?.revision ?? 0,
			idempotencyKey: `recovery-${crypto.randomUUID()}`,
			enabled: policy?.enabled ?? false,
			accounts: policy?.accounts ?? [],
			continueAfterReset: policy?.continueAfterReset,
			groups: policy?.groups,
			goOnWith: next,
		},
		now.routeAuthority,
	);
	publish({ policy: saved, goOnWith: next });
}
