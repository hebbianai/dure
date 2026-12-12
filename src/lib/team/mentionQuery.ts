// Mentions chosen in the composer (#1286 design v2, 9.2): a post carries
// the principals a person picked from the list, by id. The text keeps an
// `@handle` for people to read; what was picked and is still written is
// what the post names.
import { mentionedHandles, parseMessageContent } from "@/lib/team/messageContent";
import type { PrincipalId, TeamPrincipal } from "@/lib/team/teamModel";

/** The `@` word the caret is in, if it may become a mention. */
export interface MentionQuery {
	/** Where its `@` is. */
	start: number;
	/** Where it ends: the caret. */
	end: number;
	query: string;
}

const QUERY = /(^|[^\p{L}\p{N}_.@-])@([A-Za-z0-9._-]{0,63})$/u;

export function mentionQueryAt(
	text: string,
	caret: number,
): MentionQuery | undefined {
	const match = QUERY.exec(text.slice(Math.max(0, caret - 80), caret));
	if (!match) return undefined;
	const query = match[2];
	return { start: caret - query.length - 1, end: caret, query };
}

/** The principals that fit what was typed, best first: a handle or a name
 * word that starts with it, then one that holds it. */
export function matchMentionCandidates(
	candidates: readonly TeamPrincipal[],
	query: string,
	limit = 8,
): TeamPrincipal[] {
	const needle = query.toLowerCase();
	const rank = (principal: TeamPrincipal) => {
		const handle = principal.handle.toLowerCase();
		const words = principal.name.toLowerCase().split(/\s+/);
		if (handle.startsWith(needle)) return 0;
		if (words.some((word) => word.startsWith(needle))) return 1;
		if (
			handle.includes(needle) ||
			principal.name.toLowerCase().includes(needle)
		)
			return 2;
		return undefined;
	};
	return candidates
		.flatMap((principal) => {
			const at = rank(principal);
			return at === undefined ? [] : [{ principal, at }];
		})
		.sort(
			(a, b) => a.at - b.at || a.principal.name.localeCompare(b.principal.name),
		)
		.slice(0, limit)
		.map(({ principal }) => principal);
}

/** The text with the typed `@query` replaced by the chosen handle and a
 * space, and where the caret goes. */
export function insertMention(
	text: string,
	query: MentionQuery,
	handle: string,
): { text: string; caret: number } {
	const inserted = `@${handle} `;
	return {
		text: text.slice(0, query.start) + inserted + text.slice(query.end),
		caret: query.start + inserted.length,
	};
}

/** The chosen principals the body still mentions. A mention the person
 * deleted from the text is not sent. */
export function draftMentions(
	body: string,
	chosen: readonly TeamPrincipal[],
): PrincipalId[] {
	const written = mentionedHandles(parseMessageContent(body));
	return [
		...new Set(
			chosen
				.filter((principal) => written.has(principal.handle))
				.map((principal) => principal.id),
		),
	];
}
