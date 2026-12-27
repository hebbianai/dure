import type { AccountNotice } from "../../../cli/lib/contracts/launch-account.mjs";
import {
	accountChoiceLabel,
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { sentences, t } from "@/lib/i18n";
import { timeUntil } from "@/lib/ui/moment";
import { accountLimitMessage } from "@/lib/agents/accountLimitNotice";
import type { AccountProfile, Provider } from "@/types";
import type { CloudPlace } from "./cloudPlace";

export interface LaunchAccountNotice {
	notice: AccountNotice;
	selected: string | null;
	chosen: string | null;
	cloud?: CloudPlace;
	suggestion?: { from: string | null; id: string; name: string };
}

/** Keep the names shown at launch. A local nickname never names a server login. */
export function describeLaunchAccount(
	notice: AccountNotice,
	selected: string | null,
	chosen: string | null,
	provider: Provider,
	accounts: readonly AccountProfile[],
	registry?: BackendLoginRegistry,
	cloud?: CloudPlace,
): LaunchAccountNotice {
	const pool = registry
		? registryLoginChoices(provider, registry, accounts)
		: appAccountChoices(provider, accounts);
	const { choiceOf } = pool;
	// A local menu takes the app ID even when a recovery group names its alias.
	const menuId = (id: string) =>
		accounts.find((item) => item.provider === provider && choiceOf(item.id) === choiceOf(id))?.id ?? choiceOf(id);
	const target = notice.reason === "limit" ? notice.alternative : undefined;
	const ids = [selected, chosen, target];
	const label = (id: string) => {
		const row = pool.choices.find((item) => item.id === choiceOf(id));
		if (!row) return id;
		const name = accountChoiceLabel(row);
		return (ids.includes(null) && name === t("agents.quickDispatch.defaultAccount")) || (ids.includes(name) && name !== id) ||
			pool.choices.some((other) => other !== row && accountChoiceLabel(other) === name)
			? id : name;
	};
	return {
		notice,
		selected: selected === null ? null : label(selected),
		chosen: chosen === null ? null : label(chosen),
		cloud,
		...(target ? {
			suggestion: { from: chosen === null ? null : menuId(chosen), id: menuId(target), name: label(target) },
		} : {}),
	};
}

/** The name a start's line gives the login `id`. */
export function launchAccountName(
	id: string,
	provider: Provider,
	accounts: readonly AccountProfile[],
	registry?: BackendLoginRegistry,
): string | null {
	return describeLaunchAccount({ reason: "planned" }, id, id, provider, accounts, registry).chosen;
}

export interface StartNote {
	text: string;
	/** The parts a line break must not cut: the account's name and the time. */
	whole?: readonly string[];
	suggestion?: LaunchAccountNotice["suggestion"];
	warning?: string;
}

export function launchAccountNote(account: LaunchAccountNotice, replied: boolean, expired: boolean): StartNote {
	const { notice, selected, chosen, suggestion } = account;
	if (expired) return { text: t("work.new.accountSwitched", { chosen: chosen ?? t("work.new.defaultAccount") }) };
	return {
		text: launchAccountMessage(account),
		whole: notice.reason === "first"
			? [chosen ?? "", ...(notice.resetsAtMs === undefined ? [] : [timeUntil(notice.resetsAtMs)])]
			: undefined,
		suggestion,
		warning: !replied && notice.reason === "limit" && selected === chosen && !suggestion
			? t("work.new.accountFirstReply")
			: undefined,
	};
}

/** When the note's reason ends, if it says a time. */
export function launchAccountReset({ notice }: LaunchAccountNotice): number | undefined {
	return notice.reason === "limit" ? notice.limit.resetsAtMs
		: notice.reason === "first" ? notice.resetsAtMs : undefined;
}

function launchAccountMessage(account: LaunchAccountNotice): string {
	const { notice } = account;
	const selected = account.selected ?? t("work.new.defaultAccountSubject");
	const chosen = account.chosen ?? t("work.new.defaultAccount");
	if (notice.reason === "planned")
		return t("work.new.accountReplay", { chosen });
	if (notice.reason === "first") {
		const vars = { chosen, left: notice.leftPercent };
		return notice.resetsAtMs === undefined
			? t("work.new.accountFirst", vars)
			: t("work.new.accountFirstWeek", { ...vars, time: timeUntil(notice.resetsAtMs) });
	}
	return sentences([accountLimitMessage(selected, notice.limit), launchOutcome(account, chosen)]);
}

function launchOutcome(account: LaunchAccountNotice, chosen: string) {
	const { suggestion, cloud } = account;
	if (account.selected !== account.chosen) return t("work.new.accountSwitched", { chosen });
	if (suggestion) return t("work.new.accountAlternative", { chosen, alternative: suggestion.name });
	if (cloud?.environmentId) return t("work.new.accountCloudOwned", { chosen });
	if (cloud) return t("work.new.accountCloudUnverified", { chosen });
	return t("work.new.accountKept", { chosen });
}
