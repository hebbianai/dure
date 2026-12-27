import { recentAgent } from "@/lib/team/recentConversations";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { beginsWith, idBeginning, shortIds } from "../../../cli/lib/short-id.mjs";

export function workIdentity({ direct, agent, child }: WorkConversationRow) {
	return {
		profile: direct?.source.profile ?? agent?.profile ?? child?.profile,
		agentId: agent?.id ?? (direct && recentAgent(direct)?.agentId) ?? child?.agentId,
		conversationId: direct?.conversation,
	};
}

function ids(row: WorkConversationRow) {
	const { agentId, conversationId } = workIdentity(row);
	return [agentId, conversationId].filter((id): id is string => id !== undefined);
}

/** A copied ID works with either kind of target accepted by the CLI. */
export function workShortIds(rows: readonly WorkConversationRow[]) {
	return shortIds(rows.flatMap(ids));
}

export function selectWorkRow(rows: readonly WorkConversationRow[], id: string) {
	const beginning = idBeginning(id);
	const exact = rows.filter((row) => ids(row).includes(id));
	const matches = exact.length ? exact : rows.filter((row) => ids(row).some((value) => beginsWith(value, beginning)));
	if (matches.length === 0) throw new Error("No such Work row. Run dure client work list.");
	if (matches.length > 1) {
		const show = workShortIds(matches);
		const names = matches.map((row) => [workIdentity(row).profile, ...ids(row).map(show)].join(" "));
		throw new Error(`Several Work rows match. Use --profile or a longer ID. ${names.join(", ")}`);
	}
	return matches[0];
}
