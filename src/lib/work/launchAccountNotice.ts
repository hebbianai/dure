import {
	type AccountChoice,
	type AccountNotice,
	validAccountNotice,
} from "../../../cli/lib/contracts/launch-account.mjs";
import {
	parseAgentExecutionProfileV1,
	sameAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import {
	accountChoiceLabel,
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { sentences, t } from "@/lib/i18n";
import { invalidRunReceipt } from "@/lib/ipc/dureAgentRun";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { momentLabel } from "@/lib/ui/moment";
import type { AccountProfile, Provider } from "@/types";
import type { PreparedNewAgent } from "./newAgentAttempt";

/** A preview may replace only an app-selected account and must explain it.
 * Apply and recovery keep the exact profile the backend recorded. */
export function acceptLaunchAccount(
	start: PreparedNewAgent,
	result: Record<string, unknown>,
	choice: AccountChoice,
): PreparedNewAgent {
	const receipt = asRecord(result.receipt);
	const plan = asRecord(receipt?.plan);
	const request = asRecord(plan?.request);
	const login = parseAgentExecutionProfileV1(request?.executionProfile);
	const selected = start.body.executionProfile;
	const notice = result.accountNotice;
	if (
		result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		!isDureDomainIdV1(plan?.agentId) ||
		asRecord(plan?.authority)?.backendId !== start.route.backend.id ||
		request?.idempotencyKey !== start.body.idempotencyKey ||
		request?.providerId !== start.body.providerId ||
		selected?.kind !== "credential_reference" ||
		login?.kind !== "credential_reference" ||
		!login.credential_generation ||
		(notice !== undefined && !validAccountNotice(notice, choice)) ||
		(!sameAgentExecutionProfileV1(login, selected) &&
			(!notice ||
				choice !== "app_selected" ||
				login.reference_id === selected.reference_id))
	)
		throw invalidRunReceipt();
	return {
		...start,
		body: { ...start.body, executionProfile: login },
		accountNotice: notice,
	};
}

export interface LaunchAccountNotice {
	notice: AccountNotice;
	selected: string;
	chosen: string;
	suggestion?: { from: string; id: string; name: string };
}

/** Keep the names shown at launch. A local nickname never names a server login. */
export function describeLaunchAccount(
	notice: AccountNotice,
	selected: string,
	chosen: string,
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
	const label = (id: string) => {
		const row = pool.choices.find((item) => item.id === choiceOf(id));
		if (!row) return id;
		const name = accountChoiceLabel(row);
		return (ids.includes(name) && name !== id) ||
			pool.choices.some((other) => other !== row && accountChoiceLabel(other) === name)
			? id : name;
	};
	return {
		notice,
		selected: label(selected),
		chosen: label(chosen),
		...(target ? {
			suggestion: { from: menuId(chosen), id: menuId(target), name: label(target) },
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
