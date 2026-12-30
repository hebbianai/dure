import { sentences, t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";
import { timeUntil } from "@/lib/ui/moment";
import type { launchAccountNote } from "./launchAccountNotice";
import type { ProviderNotice } from "../../../cli/lib/contracts/launch-provider.mjs";

export type LaunchProviderNotice = { provider: Provider; notice: ProviderNotice };

export function providerChoiceLabel({ provider, notice }: LaunchProviderNotice) {
	const label = PROVIDERS[provider].label;
	return notice.accountName
		? t("work.new.providerLogin", { label, account: notice.accountName })
		: label;
}

export function providerRoomLabel({ notice }: LaunchProviderNotice) {
	if (notice.reason !== "room" || notice.leftPercent === undefined) return undefined;
	const left = { left: notice.leftPercent };
	return notice.window === "weekly" ? t("work.new.providerWeek", left)
		: notice.window === "5h" ? t("work.new.providerFive", left) : t("work.new.providerUsage", left);
}

/** A receipt refers to the recorded choice, never a new suggestion. */
export function launchProviderNote(choice: LaunchProviderNotice, expired: boolean): ReturnType<typeof launchAccountNote> {
	const { notice } = choice;
	const label = providerChoiceLabel(choice);
	const selected = { label };
	const room = providerRoomLabel(choice);
	let text: string;
	if (notice.reason === "only_login") text = t("work.new.providerOnly", selected);
	else if (notice.reason === "planned") text = t("work.new.providerPlanned", selected);
	else if (expired || !room)
		text = t("work.new.providerPicked", selected);
	else {
		text = notice.resetsAtMs
			? t("work.new.providerReset", { label, room, time: timeUntil(notice.resetsAtMs) })
			: t("work.new.providerRoom", { label, room });
	}
	if (notice.leftOut?.length) text = sentences([text, t("work.new.providerSkipped")]);
	return { text, whole: [label], warning: undefined, suggestion: undefined };
}
