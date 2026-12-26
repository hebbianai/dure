import {
	isSwitchReplaceable,
	isSwitchUnconfirmed,
	isSwitchUnderWay,
} from "@/lib/agents/accountSwitchFailure";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { accountOfLoginId } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type { AccountProfile, DeferredCredentialSwitchIntentV1 } from "@/types";

type CredentialSwitcherState =
	| "switching"
	| "error"
	| "pending"
	/** Dure couldn't learn in time whether the switch went ahead. */
	| "unconfirmed"
	| "ready";

/** What a pane's account trigger says about its switch, in one place. */
export interface CredentialSwitcherLabel {
	state: CredentialSwitcherState;
	/** Full sentence: the accessible name and tooltip. */
	description: string;
	/** The open menu's header: the sentence without the "Account switch
	 * failed" the trigger right above it already says (#2662). */
	header: string;
	/** Visible words that never fold: only a running or failed switch. */
	status?: string;
	/** The account the trigger shows, "→ Work" while a switch waits. Absent
	 * beside status words: they fill the capped trigger on their own, and the
	 * name would only show as a clipped fragment. */
	account?: string;
	/** A switch waits for the turn to end (or failed to apply), or for a
	 * check of the new account's folder. */
	scheduled: boolean;
}

interface CredentialSwitcherLabelInput {
	switching: boolean;
	failure?: string;
	pending?: Pick<
		DeferredCredentialSwitchIntentV1,
		"targetCredentialId" | "lastError"
	>;
	accounts: readonly (Pick<AccountProfile, "id" | "name"> &
		Partial<Pick<AccountProfile, "dir">>)[];
	currentAccount?: Pick<AccountProfile, "name">;
	/** The sentence when no switch is running, waiting or failed. */
	restingDescription: string;
	/** While a switch is under way, the account the agent still runs on:
	 * choosing it keeps it and ends that switch (#3836), unless its backend
	 * is `outdated` and needs an update first. */
	staysOn?: { readonly account: string; readonly outdated?: true };
}

/** A waiting switch names its target, not the words "switch pending": the
 * target is the one fact the trigger has room for (#985). */
export function credentialSwitcherLabel({
	switching,
	failure,
	pending,
	accounts,
	currentAccount,
	restingDescription,
	staysOn,
}: CredentialSwitcherLabelInput): CredentialSwitcherLabel {
	const failureDescription = credentialSwitchFailureDescription(failure);
	const pendingError = credentialSwitchFailureDescription(pending?.lastError);
	const target = pending && accountName(pending.targetCredentialId, accounts);
	// A switch the backend still drives says so, as a waiting switch, and
	// finishes by itself, also when a switch that waited for the turn met it
	// (#2662).
	const underWay =
		!switching &&
		(isSwitchUnderWay(failure) ||
			(!failureDescription && isSwitchUnderWay(pending?.lastError)));
	const replaceable =
		underWay &&
		(isSwitchReplaceable(failure) ||
			(!failureDescription && isSwitchReplaceable(pending?.lastError)));
	const unsure =
		!switching &&
		(isSwitchUnconfirmed(failure) ||
			(!failureDescription && isSwitchUnconfirmed(pending?.lastError)));
	const state: CredentialSwitcherState = switching
		? "switching"
		: underWay
			? "pending"
			: unsure
				? "unconfirmed"
				: failureDescription || pendingError
					? "error"
					: pending
					? "pending"
					: "ready";
	const status = switching
		? t("agents.account.switchInProgress")
		: state === "error"
			? t("agents.account.switchFailed")
			: undefined;
	const description = switching
		? t("agents.account.switchInProgress")
		: (underWay || unsure) && failureDescription
			? failureDescription
			: failureDescription
				? `${t("agents.account.switchFailed")}: ${failureDescription}`
			: (underWay || unsure) && pendingError
				? pendingError
			: pendingError
				? t("agents.account.scheduleSwitchFailed", { error: pendingError })
				: target
					? t("agents.account.switchAfterTurn", { name: target })
					: restingDescription;
	// At its first stage another pick replaces the switch that waits (#3827),
	// and the account the agent still runs on can end it (#3836): the menu
	// says so. Past it, the sentence alone.
	const waitsOn = underWay ? (failureDescription ?? pendingError) : undefined;
	return {
		state,
		description,
		header: waitsOn
			? !replaceable
				? waitsOn
				: staysOn !== undefined
				? t(
						staysOn.outdated
							? "agents.accountSwitch.underWayStayNeedsUpdate"
							: "agents.accountSwitch.underWayOrStay",
						{ sentence: waitsOn, account: staysOn.account },
					)
				: t("agents.accountSwitch.underWayOrChoose", { sentence: waitsOn })
			: !switching && failureDescription
				? failureDescription
				: description,
		status,
		account: status
			? undefined
			: target
				? t("agents.account.switchTarget", { name: target })
				: (currentAccount?.name ?? t("common.default")),
		scheduled: target !== undefined || underWay,
	};
}

function accountName(
	id: string | null,
	accounts: CredentialSwitcherLabelInput["accounts"],
): string {
	if (id === null) return t("common.default");
	return accountOfLoginId(accounts, id)?.name ?? id;
}
