import type { RecoveryPolicy } from "@/lib/agents/accountRecoveryContract";
import { forgetAccountName } from "@/lib/agents/accountRename";
import { providerAccountRemoval } from "@/lib/agents/providerSignIn";
import {
	loginLeavesWithAccount,
	loginReferenceIds,
} from "@/lib/agents/registeredLoginAccounts";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";
import type { AccountProfile } from "@/types";

type Snapshots = readonly Pick<
	RecoverySettingsSnapshot,
	"providerId" | "profiles" | "policy"
>[];

/** The policy's accounts and groups without the login of `ids`, or null
 * when it names the login nowhere. A group left with one account goes: a
 * group names at least two. */
function policyWithoutLogin(
	policy: Pick<RecoveryPolicy, "accounts" | "groups">,
	ids: ReadonlySet<string>,
): Pick<RecoveryPolicy, "accounts" | "groups"> | null {
	const accounts = policy.accounts.filter(
		({ profile }) => !ids.has(profile.referenceId),
	);
	const groups = policy.groups.map((group) => ({
		...group,
		accounts: group.accounts.filter((id) => !ids.has(id)),
	}));
	const changed =
		accounts.length < policy.accounts.length ||
		groups.some(
			(group, index) =>
				group.accounts.length < policy.groups[index].accounts.length,
		);
	if (!changed) return null;
	return { accounts, groups: groups.filter((group) => group.accounts.length > 1) };
}

/**
 * Whether removing the account from the app takes its login out of this
 * computer's automatic recovery (#2659): the policy allows it or one of its
 * groups names it, by the registry last read, and the login leaves the
 * app's list with the account. What the confirmation says; the removal
 * itself asks the backend again.
 */
export function accountInRecovery(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots: Snapshots | undefined,
): boolean {
	const policy = snapshots?.find(
		({ providerId }) => providerId === account.provider,
	)?.policy;
	return (
		!!policy &&
		loginLeavesWithAccount(account, snapshots) &&
		policyWithoutLogin(policy, new Set(loginReferenceIds(account, snapshots))) !==
			null
	);
}

/**
 * Takes the login of an account a person removes from the app out of this
 * computer's recovery policy, groups included, so Agents no longer move to
 * an account the person no longer sees. Agents running on it stay. Decides
 * by the backend's registry and policy as it reads them now, since the
 * page's may be older or missing a provider. Only when the backend can't
 * answer does the registry last read decide: an account it doesn't place
 * in recovery leaves all the same, and one it does, or a registry never
 * read, makes this throw. Writes the policy once; throws when it can't.
 */
async function leaveRecovery(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots: Snapshots | undefined,
): Promise<void> {
	const client = createAccountRecoveryClient("local");
	const now = await client.get(account.provider).catch((error: unknown) => {
		if (snapshots && !accountInRecovery(account, snapshots)) return null;
		throw error;
	});
	if (!now?.policy) return;
	const { policy } = now;
	const without =
		loginLeavesWithAccount(account, [now]) &&
		policyWithoutLogin(policy, new Set(loginReferenceIds(account, [now])));
	if (!without) return;
	await client.put(
		{
			providerId: account.provider,
			expectedRevision: policy.revision,
			idempotencyKey: `recovery-${crypto.randomUUID()}`,
			enabled: policy.enabled,
			accounts: without.accounts,
			continueAfterReset: policy.continueAfterReset,
			groups: without.groups,
		},
		now.routeAuthority,
	);
}

/**
 * Removes one of this computer's accounts from the app's list, as a person
 * confirmed (#2659). Its login leaves automatic recovery first; when Dure
 * can't make sure it did, the account stays (`recovery_failed`). An
 * account whose sign-in Dure keeps is then removed with it in the terminal
 * `run` opens (`unopened` when it could not); another keeps its folder and login,
 * and the name its backend keeps goes. Either way the backend forgets the
 * account's own ID (#3202), so it stops checking the account's usage and a
 * phone no longer offers it; agents running on it keep running.
 */
export async function removeAccountFromApp(
	account: AccountProfile,
	snapshots: Snapshots | undefined,
	run: (
		removal: NonNullable<ReturnType<typeof providerAccountRemoval>>,
	) => Promise<boolean>,
): Promise<"removed" | "unopened" | "recovery_failed"> {
	try {
		await leaveRecovery(account, snapshots);
	} catch {
		return "recovery_failed";
	}
	// Its sign-in goes with it; the terminal says how that went, and a removal
	// that failed brings the account back on the next sync.
	const removal = providerAccountRemoval(account);
	if (removal && !(await run(removal))) return "unopened";
	// The backend finds the name by the account's ID, so the name goes first;
	// the removal queues the forget of the ID, which the account publication
	// sends (#3202).
	await forgetAccountName(account, snapshots).catch(() => {});
	useStore.getState().removeAccount(account.id);
	return "removed";
}
