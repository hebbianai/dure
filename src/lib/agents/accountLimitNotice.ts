import type { AccountLimit } from "../../../cli/lib/contracts/launch-account.mjs";
import { sentences, t } from "@/lib/i18n";
import type { LimitNotice } from "@/lib/ipc/dureAgentNotices";
import { momentLabel } from "@/lib/ui/moment";

/** The same login and window in New and in a notice about stopped agents. */
export function accountLimitMessage(
	selected: string,
	{ window, scope, resetsAtMs }: AccountLimit,
): string {
	const limit =
		window === "5h"
			? t("work.new.fiveHourLimit")
			: window === "weekly"
				? t("work.new.weeklyLimit")
				: t("work.new.usageLimit");
	const vars = { selected, limit, reset: momentLabel(resetsAtMs, Date.now()) };
	return scope
		? t("work.new.modelLimited", {
				...vars,
				scope: scope === "this model" ? t("work.new.thisModel") : scope,
			})
		: t("work.new.accountLimited", vars);
}

function afterReset(count: number, waiting: number): string {
	if (waiting === 0) return count === 1
		? t("notifications.limit.waitOne") : t("notifications.limit.waitMany");
	if (waiting === count) return count === 1
		? t("notifications.limit.resumeOne") : t("notifications.limit.resumeMany");
	return waiting === 1
		? t("notifications.limit.mixedOne") : t("notifications.limit.mixedMany", { waiting });
}

export function limitNoticeMessage(limit: LimitNotice): { title?: string; body: string } {
	const { count, window, scope, resetsAtMs, waiting } = limit;
	const account = limit.account === "This account" ? t("notifications.limit.thisAccount") : limit.account;
	const messages = count === 1 ? [t("notifications.limit.stoppedOne")] : [];
	messages.push(resetsAtMs === undefined
		? t("notifications.limit.unknownReset", { account })
		: accountLimitMessage(account, { window, scope: scope?.name, resetsAtMs }));
	if (waiting !== undefined) messages.push(afterReset(count, waiting));
	return {
		title: count > 1 ? t("notifications.limit.stoppedMany", { count }) : undefined,
		body: sentences(messages),
	};
}
