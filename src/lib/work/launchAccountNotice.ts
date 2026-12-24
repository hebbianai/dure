import type { AccountNotice } from "../../../cli/lib/contracts/launch-account.mjs";
import {
	accountChoiceLabel,
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { sentences, t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import type { AccountProfile, Provider } from "@/types";

export interface LaunchAccountNotice {
	notice: AccountNotice;
	selected: string;
	chosen: string;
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
	const own = t("common.default");
	const label = (id: string | null) => {
		if (id === null) return own;
		const row = pool.choices.find((item) => item.id === choiceOf(id));
		if (!row) return id;
		const name = accountChoiceLabel(row);
		return (name === own && ids.includes(null)) || (ids.includes(name) && name !== id) ||
			pool.choices.some((other) => other !== row && accountChoiceLabel(other) === name)
			? id : name;
	};
	return {
		notice,
		selected: label(selected),
		chosen: label(chosen),
		...(target ? {
			suggestion: { from: chosen === null ? null : menuId(chosen), id: menuId(target), name: label(target) },
		} : {}),
	};
}

export function launchAccountNote(account: LaunchAccountNotice, replied: boolean, expired: boolean) {
	const { notice, selected, chosen, suggestion } = account;
	if (expired) return { text: t("work.new.accountSwitched", { chosen }) };
	return {
		text: launchAccountMessage(account),
		suggestion,
		warning: !replied && notice.reason === "limit" && selected === chosen && !suggestion
			? t("work.new.accountFirstReply")
			: undefined,
	};
}

function launchAccountMessage({
	notice,
	selected,
	chosen,
	suggestion,
}: LaunchAccountNotice): string {
	if (notice.reason === "planned")
		return t("work.new.accountReplay", { chosen });
	const { window, scope, resetsAtMs } = notice.limit;
	const limit =
		window === "5h"
			? t("work.new.fiveHourLimit")
			: window === "weekly"
				? t("work.new.weeklyLimit")
				: t("work.new.usageLimit");
	const vars = { selected, limit, reset: momentLabel(resetsAtMs, Date.now()) };
	const why = scope
		? t("work.new.modelLimited", {
				...vars,
				scope: scope === "this model" ? t("work.new.thisModel") : scope,
			})
		: t("work.new.accountLimited", vars);
	const outcome =
		selected !== chosen
			? t("work.new.accountSwitched", { chosen })
			: suggestion
				? t("work.new.accountAlternative", { chosen, alternative: suggestion.name })
				: t("work.new.accountKept", { chosen });
	return sentences([why, outcome]);
}
