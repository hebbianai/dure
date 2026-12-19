import type { RecoveryPolicy } from "@/lib/agents/accountRecoveryContract";
import { forgetAccountName } from "@/lib/agents/accountRename";
import { openProviderAccountRemoval } from "@/lib/agents/providerSignIn";
import {
	loginLeavesWithAccount,
	loginReferenceIds,
} from "@/lib/agents/registeredLoginAccounts";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS } from "@/types";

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
 * app's list with the account.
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
 * an account the person no longer sees. Agents running on it stay. Reads
 * the policy afresh and writes it once; throws when it can't. Does nothing
 * when `accountInRecovery` is false.
 */
async function leaveRecovery(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots: Snapshots | undefined,
): Promise<void> {
	if (!accountInRecovery(account, snapshots)) return;
	const ids = new Set(loginReferenceIds(account, snapshots));
	const client = createAccountRecoveryClient("local");
	const { policy, routeAuthority } = await client.get(account.provider);
	const without = policy && policyWithoutLogin(policy, ids);
	if (!policy || !without) return;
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
		routeAuthority,
	);
}

/**
 * Removes one of this computer's accounts from the app's list, as a person
 * confirmed (#2659). Its login leaves automatic recovery first; when the
 * policy can't be written, the account stays (`recovery_failed`). An
 * account whose sign-in Dure keeps is then removed with it in a pane
 * (`unopened` when no pane could open); another keeps its folder and login,
 * and the name its backend keeps goes.
 */
export async function removeAccountFromApp(
	account: AccountProfile,
	snapshots: Snapshots | undefined,
): Promise<"removed" | "unopened" | "recovery_failed"> {
	try {
		await leaveRecovery(account, snapshots);
	} catch {
		return "recovery_failed";
	}
	// Its sign-in goes with it; the pane says how that went, and a removal
	// that failed brings the account back on the next sync.
	if (
		PROVIDERS[account.provider].accountsThroughDure &&
		!openProviderAccountRemoval(account)
	)
		return "unopened";
	useStore.getState().removeAccount(account.id);
	void forgetAccountName(account, snapshots);
	return "removed";
}
