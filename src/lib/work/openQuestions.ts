import { t } from "@/lib/i18n";
import { messagePreview } from "@/lib/team/messageContent";
import { isSecretAsk, type TeamMessage } from "@/lib/team/teamModel";

export function questionCountLabel(count: number): string {
	return count === 1 ? t("work.questions.one") : t("work.questions.many", { count });
}

/** Messages are in conversation order. The host owns the count, even when
 * the oldest open question is outside the pages held by this window. */
export function openQuestions(messages: readonly TeamMessage[]) {
	return messages.filter((message) =>
		message.ask?.state === "open" && message.threadRoot === undefined &&
		message.deletedAtMs === undefined && message.replacedBy === undefined && message.shownAs !== "removed",
	);
}

export function questionLine(message: TeamMessage): string {
	return isSecretAsk(message) ? t("team.secret.value") : messagePreview(message.body);
}
