import type { Agent } from "@/types";

/** The longest name an Agent's backend keeps (`MAX_AGENT_NAME_CHARS`). */
export const MAX_AGENT_DISPLAY_NAME_LENGTH = 60;

/** The start of `name`, at most `length` characters as its backend counts them
 * (code points), with no written character such as an emoji cut in two. */
export function cutName(name: string, length: number): string {
	let kept = "";
	let left = length;
	for (const { segment } of new Intl.Segmenter().segment(name)) {
		left -= [...segment].length;
		if (left < 0) break;
		kept += segment;
	}
	return kept;
}

export function normalizeAgentDisplayName(
	canonicalName: string,
	value: unknown,
): string | undefined {
	if (typeof value !== "string") return undefined;
	const words = value.trim().replace(/\s+/g, " ");
	if (words === canonicalName) return undefined;
	const name = cutName(words, MAX_AGENT_DISPLAY_NAME_LENGTH).trimEnd();
	return name && name !== canonicalName ? name : undefined;
}

export function agentDisplayName(
	agent: Pick<Agent, "name" | "displayName">,
): string {
	return normalizeAgentDisplayName(agent.name, agent.displayName) ?? agent.name;
}
