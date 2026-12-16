import type { ChildOutcomeV1 } from "./agentConversationTypes";

/** What became of a child Run, by the name it was started under: a part of
 * the app's notice, or of the phone's. */
interface NoticePart {
	readonly name: string;
	readonly outcome: ChildOutcomeV1;
}

/** A child results notice, as the app and the phone read it. */
interface ChildResults<Part extends NoticePart> {
	readonly parts: readonly Part[];
}

/** How a notice reads at a glance: one that asks the lead to act is drawn
 * with the attention colour, and one that only reports finished turns stays
 * muted. */
export type AgentNoticeTone = "attention" | "quiet";

export function agentNoticeTone(
	notice: ChildResults<NoticePart>,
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
export function agentNoticeGroups<Part extends NoticePart>(
	notice: ChildResults<Part>,
	nameOf: (part: Part) => string | undefined,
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
