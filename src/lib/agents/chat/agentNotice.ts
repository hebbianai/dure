import type {
	AgentChildResultsNoticeV1,
	AgentNoticePartV1,
	ChildOutcomeV1,
} from "./agentConversationTypes";

/** How a notice reads at a glance: one that asks the lead to act is drawn
 * with the attention colour, and one that only reports finished turns stays
 * muted. */
export type AgentNoticeTone = "attention" | "quiet";

export function agentNoticeTone(
	notice: AgentChildResultsNoticeV1,
): AgentNoticeTone {
	return notice.parts.some((part) => part.outcome !== "turn_completed")
		? "attention"
		: "quiet";
}

/** The children of one outcome, in the order the notice names them. */
export interface AgentNoticeGroup {
	outcome: ChildOutcomeV1;
	names: readonly string[];
}

/** The notice's parts grouped by what became of each child, each group where
 * its first child is. `nameOf` gives a child's name from the app's own
 * records; the name the backend recorded stands in where the app has none. */
export function agentNoticeGroups(
	notice: AgentChildResultsNoticeV1,
	nameOf: (part: AgentNoticePartV1) => string | undefined,
): AgentNoticeGroup[] {
	const groups: { outcome: ChildOutcomeV1; names: string[] }[] = [];
	for (const part of notice.parts) {
		const name = nameOf(part) ?? part.name;
		const group = groups.find(({ outcome }) => outcome === part.outcome);
		if (group) group.names.push(name);
		else groups.push({ outcome: part.outcome, names: [name] });
	}
	return groups;
}

/** The translation key that says what became of `count` children of one
 * outcome, named together as `{names}`. */
export function agentNoticeOutcomeKey(outcome: ChildOutcomeV1, count: number) {
	return `agents.chat.notice.${outcome}.${count === 1 ? "one" : "other"}` as const;
}
