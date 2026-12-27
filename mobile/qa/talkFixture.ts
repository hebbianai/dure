/**
 * What agents said to the person, for design captures (#2824): the list on
 * home (`home.ts?talks=`) and one conversation (`talk.ts`).
 */
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { RecentSource } from "@/lib/team/recentConversations";

const MINUTE = 60_000;

/** `one`, `few` (3), `many` (12 that wait among 40), `old`: one computer
 * can't be reached, or `servers`: two servers the computer asks too, one of
 * them out of reach. */
export type TalksScenario = "none" | "one" | "few" | "many" | "old" | "servers";

const SAID: readonly (readonly [string, string, number])[] = [
	["login-fix", "Two ways to fix the login bug. A keeps the old tokens for a week, B is simpler but signs everyone out once. Which one?", 0],
	["release-notes", "The notes for 0.2.154 are ready. Please read the part about accounts before I publish them.", 1],
	["docs-search", "Search now finds headings. I merged it.", 0],
	["phone-captures", "Here are the light and dark captures of the new settings page.", 6],
	["backend-store", "The migration took 41 seconds on the copy of your store. No row was lost.", 0],
];

function row(index: number, waits: boolean, now: number, agentId: string | undefined): TeamRecentConversation {
	const [name, text, files] = SAID[index % SAID.length];
	const agent = index < SAID.length ? name : `${name}-${Math.floor(index / SAID.length) + 1}`;
	return {
		conversation: `cnv-${index}`,
		kind: "dm",
		with: [{ principal: `prn-${agent}`, kind: "agent", agentId: agentId ?? `agent-${agent}`, name: agent }],
		newest: { seq: 9, atMs: now - (3 + index * 17) * MINUTE, author: `prn-${agent}`, text, files },
		unread: waits ? 1 + (index % 3) : 0,
		asking: 0,
		lastReadSeq: waits ? 8 : 9,
	};
}

/** `agents`: those home lists, whose marks the first conversations wear. */
export function talksFixture(
	scenario: TalksScenario,
	agents: readonly string[],
	now = Date.now(),
): readonly RecentSource[] {
	const [count, waiting] = { none: [0, 0], one: [1, 1], few: [3, 2], many: [40, 12], old: [4, 1], servers: [6, 2] }[scenario];
	const rows = Array.from({ length: count }, (_, index) => row(index, index < waiting, now, agents[index]));
	const source = (id: string, label: string, reachable: boolean, of: readonly TeamRecentConversation[]): RecentSource => ({
		id,
		label,
		reachable,
		readAtMs: now - (reachable ? 0 : 95 * MINUTE),
		rows: of,
	});
	if (count === 0) return [];
	if (scenario === "servers")
		return [
			source("laptop", "MacBook Pro", true, rows.filter((_, index) => index % 3 === 0)),
			source('["laptop","build"]', "build-01", true, rows.filter((_, index) => index % 3 === 1)),
			source('["laptop","gpu"]', "gpu-01", false, rows.filter((_, index) => index % 3 === 2)),
		];
	if (scenario !== "old") return [source("laptop", "MacBook Pro", true, rows)];
	return [
		source("laptop", "MacBook Pro", true, rows.filter((_, index) => index % 2 === 0)),
		source("studio", "Studio Mac mini", false, rows.filter((_, index) => index % 2 === 1)),
	];
}
