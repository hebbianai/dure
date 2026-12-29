import { AccountMenuLabel } from "@/components/usage/AccountMenuLabel";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import {
	type AccountMenuLimit,
	accountMenuLimit,
	accountMenuLimitDescription,
} from "@/lib/usage/accountMenuLimit";
import {
	providerAccountMeter,
	registeredLoginMeter,
} from "@/lib/usage/accountUsageMeter";
import {
	accountSignInExpiryText,
	accountSignedOutText,
} from "@/lib/usage/usageLabels";
import type { Provider } from "@/types";

/** A row, the provider's default login (`id` null) among them. */
export type AccountRow = Omit<AccountChoice, "id"> & { id: string | null };

/** The status line of a login a backend observed, when its windows say
 * nothing: signed out, or nothing known yet. While the backend is still
 * observing (`checking`), a row it has not answered for says so. A row of
 * this computer (`localUsage`) takes only "signed out" from the reading
 * (#2658): its numbers are this computer's, and a login nobody could check
 * shows what was known. */
function loginStatus(
	row: AccountRow,
	provider: Provider,
	limit: AccountMenuLimit | null,
	checking: boolean,
	localUsage: boolean,
): string | undefined {
	if (row.id === null) return undefined;
	if (row.blocked) return t("agents.status.hasOwnFiles");
	if (row.reading?.signedIn === false)
		return accountSignedOutText(row.reading.signedOut, provider);
	if (row.reading && !localUsage)
		return accountMenuLimitDescription(limit) === ""
			? t("usage.account.notCheckedYet")
			: undefined;
	return checking ? t("common.checking") : undefined;
}

/** What a menu's row says its login has left: a remote backend's own reading,
 * or with `localUsage` what this computer's collector has. */
export function useAccountRowLimit(
	provider: Provider,
	{ open, localUsage }: { open: boolean; localUsage: boolean },
) {
	const usage = useAccountUsageReport(provider, open && localUsage);
	return (account: AccountRow, model?: string | null): AccountMenuLimit | null => {
		const nowSec = Date.now() / 1000;
		return accountMenuLimit(
			account.reading && !localUsage
				? registeredLoginMeter(account.reading.usage, nowSec, model)
				: usage
					? providerAccountMeter(
							provider,
							usage,
							account.id ?? undefined,
							account.dir,
							nowSec,
							model,
						)
					: null,
			nowSec,
		);
	};
}

/** A login in a menu: its name, and what it has left or why it can't run. */
export function AccountRowLabel({
	account,
	provider,
	limit,
	checking = false,
	localUsage,
	note,
}: {
	account: AccountRow;
	provider: Provider;
	limit: AccountMenuLimit | null;
	checking?: boolean;
	localUsage: boolean;
	/** Why it can't be chosen here, in place of what it has left. */
	note?: string;
}) {
	const named =
		account.id === null
			? { name: account.name }
			: accountChoiceName({ ...account, id: account.id });
	return (
		<AccountMenuLabel
			label={named.name}
			secondary={named.id}
			limit={limit}
			detail={note ?? loginStatus(account, provider, limit, checking, localUsage)}
			detailTone={
				account.blocked || account.reading?.signedIn === false
					? "warn"
					: undefined
			}
			expiry={
				account.id !== null && account.reading?.signedIn !== false
					? (accountSignInExpiryText(account.reading?.loginExpiresAtMs) ?? undefined)
					: undefined
			}
		/>
	);
}
