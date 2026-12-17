import { t } from "@/lib/i18n";

/** How a line about an agent's conversation names the running Agent that
 * continues it: by that Agent's title (`agentTitle`, as its row and pane
 * header show it), or, when that is the agent's own title, as another Agent
 * with the same name, which the repeated title cannot say. */
export function conversationContinuationName(
	ownTitle: string,
	continuingTitle: string,
): string {
	return continuingTitle === ownTitle
		? t("terminal.recovery.sameNameAgent")
		: continuingTitle;
}
