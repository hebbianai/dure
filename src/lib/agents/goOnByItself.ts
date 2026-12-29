import type {
	RecoveryAccount,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import {
	knownBackendLogins,
	publishRecoverySettings,
} from "@/lib/agents/backendLoginRegistry";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import type { Provider } from "@/types";

/** The accounts of other providers that a provider's agents go on with by
 * themselves at a limit (#2857): Chats and terminals apart, each allowed on a
 * line of its own. */
export type GoOnLists = Pick<
	RecoverySettingsSnapshot,
	"goOnWith" | "terminalsGoOnWith"
>;

/** Which of `GoOnLists` an agent goes by. */
export type GoOnList = keyof GoOnLists;

/** Whether Dure moves `from`'s agents to another provider by itself. */
export function goesOnByItself(from: Provider): boolean {
	return from === "claude" || from === "codex";
}

/** What a backend declares when its agents that go by `list` go on with `to`
 * by themselves, beside having the lists: an older one takes Claude into them
 * and moves nobody there. */
export function goesOnCapabilities(to: Provider, list: GoOnList): readonly string[] {
	if (to !== "claude") return [];
	return [
		list === "goOnWith"
			? "account_recovery.go_on_with.to_claude.v1"
			: "account_recovery.terminals_go_on_with.to_claude.v1",
	];
}

/** Both lists as `change` leaves them, to save together: a save that names
 * only the Chats' would shorten the terminals' too. Without the terminals'
 * from a backend that has none. */
export function changedGoOnLists(
	lists: GoOnLists,
	change: (accounts: RecoveryAccount[], list: GoOnList) => RecoveryAccount[],
): { goOnWith: RecoveryAccount[]; terminalsGoOnWith?: RecoveryAccount[] } {
	return {
		goOnWith: change(lists.goOnWith ?? [], "goOnWith"),
		...(lists.terminalsGoOnWith && {
			terminalsGoOnWith: change(lists.terminalsGoOnWith, "terminalsGoOnWith"),
		}),
	};
}

/** Lets `from`'s agents that go by `list` on one backend go on with `login`'s
 * provider by themselves at a limit (#2857), beside whatever its recovery
 * settings say now. */
export async function allowGoingOn(
	backendProfileId: string,
	from: Provider,
	login: RecoveryProfile,
	list: GoOnList,
): Promise<void> {
	const client = createAccountRecoveryClient(backendProfileId);
	const now = await client.get(from);
	const { policy, goOnWith, terminalsGoOnWith } = now;
	// Onto what the window holds by then: a menu may read the logins meanwhile.
	const publish = (next: Pick<typeof now, "policy"> & GoOnLists) => {
		const known = knownBackendLogins(backendProfileId, from);
		if (known) publishRecoverySettings(from, known, { ...known, ...next });
	};
	// Another window may have allowed it since.
	if (
		now[list]?.some((account) => account.profile.providerId === login.providerId)
	) {
		publish({ policy, goOnWith, terminalsGoOnWith });
		return;
	}
	const names = knownBackendLogins(
		backendProfileId,
		login.providerId as Provider,
	)?.names;
	const allowed = {
		profile: login,
		name: names?.get(login.credentialGeneration) ?? login.referenceId,
	};
	const next = changedGoOnLists(now, (accounts, each) =>
		each === list ? [...accounts, allowed] : accounts,
	);
	const saved = await client.put(
		{
			providerId: from,
			expectedRevision: policy?.revision ?? 0,
			idempotencyKey: `recovery-${crypto.randomUUID()}`,
			enabled: policy?.enabled ?? false,
			accounts: policy?.accounts ?? [],
			continueAfterReset: policy?.continueAfterReset,
			groups: policy?.groups,
			...next,
		},
		now.routeAuthority,
	);
	publish({ policy: saved, ...next });
}
