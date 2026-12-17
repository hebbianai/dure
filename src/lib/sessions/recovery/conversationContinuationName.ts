import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

type NamedAgent = Pick<Agent, "name" | "displayName">;

/** How a line about `agent`'s conversation names the running Agent that
 * continues it: by its title, or, when that is `agent`'s own title (a
 * conversation resumed under the same name keeps it), as another Agent with
 * the same name, which the repeated title cannot say. */
export function conversationContinuationName(
	agent: NamedAgent,
	continuing: NamedAgent,
): string {
	const name = agentDisplayName(continuing);
	return name === agentDisplayName(agent)
		? t("terminal.recovery.sameNameAgent")
		: name;
}
