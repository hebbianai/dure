import type { Agent } from "@/types";

/** The longest name an Agent's backend keeps (`MAX_AGENT_NAME_CHARS`). */
export const MAX_AGENT_DISPLAY_NAME_LENGTH = 60;

export function normalizeAgentDisplayName(
	canonicalName: string,
	value: unknown,
): string | undefined {
	if (typeof value !== "string") return undefined;
	const words = value.trim().replace(/\s+/g, " ");
	if (words === canonicalName) return undefined;
	const name = [...words]
		.slice(0, MAX_AGENT_DISPLAY_NAME_LENGTH)
		.join("")
		.trimEnd();
	return name && name !== canonicalName ? name : undefined;
}

export function agentDisplayName(
	agent: Pick<Agent, "name" | "displayName">,
): string {
	return normalizeAgentDisplayName(agent.name, agent.displayName) ?? agent.name;
}
