/**
 * Home's Messages section (#2824): one row per conversation with an agent
 * that said something to the person, of every paired computer, what waits for
 * them on top. A row opens the conversation; the agent's own row in the list
 * below still opens its session.
 *
 * Which conversations there are, their order and which of them wait is the
 * desktop's own logic (`@/lib/team/recentConversations`). This file only
 * draws it.
 */

import {
	type RecentListRow,
	type RecentSource,
	recentAgent,
	recentList,
	recentWaiting,
	staleSources,
	waitsForPerson,
} from "@/lib/team/recentConversations";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { sourceOpenable, type UnifiedSource } from "./allSessions";
import iconFile from "./assets/icon-file.svg";
import iconMessage from "./assets/icon-message-square.svg";
import { agentDot, element, glyph, groupHeading, withMessageLang } from "./dom";
import { type HomeRow, homeRowDisplayState, markedAgentId } from "./homeProjection";
import { t } from "./i18n";
import { isServer } from "./personalPlaces";
import { providerGlyph } from "./providerGlyph";
import { relativeTime } from "./relativeTime";
import { staleText } from "./talkView";
import "./homeTalks.css";

/** How many rows show while the section is closed: those that wait, up to the
 * most, and the newest others up to the least. The agents below stay in
 * reach. */
const MOST_WAITING = 5;
const LEAST_SHOWN = 3;

interface HomeTalk {
	readonly talk: RecentListRow;
	/** Its agent as home lists it, if it does. */
	readonly agent?: HomeRow;
}

export interface HomeTalks {
	readonly sources: readonly RecentSource[];
	readonly rows: readonly HomeTalk[];
}

/** Every conversation with its agent's row, in the list's order. */
export function homeTalks(sources: readonly RecentSource[], rows: readonly HomeRow[], first?: string): HomeTalks {
	const agents = new Map<string, HomeRow>();
	for (const row of rows) {
		const id = markedAgentId(row);
		if (id !== undefined && !agents.has(id)) agents.set(id, row);
	}
	return {
		sources,
		rows: [...recentList(sources)].sort((a, b) => Number(b.key === first) - Number(a.key === first)).map((talk) => {
			const id = recentAgent(talk.row)?.agentId;
			const agent = id === undefined ? undefined : agents.get(id);
			return { talk, ...(agent ? { agent } : {}) };
		}),
	};
}

/** The way from a conversation to its agent: its project, and its session,
 * where home lists the agent and its session opens. */
export function agentWay(
	rows: readonly HomeRow[],
	agentId: string,
	open: (source: UnifiedSource) => void,
): { readonly project?: string; readonly open?: () => void } {
	const view = rows.find((row) => markedAgentId(row) === agentId);
	if (!view) return {};
	const { source } = view.row;
	return {
		...(view.projectName ? { project: view.projectName } : {}),
		...(sourceOpenable(source) ? { open: () => open(source) } : {}),
	};
}

export interface HomeTalkActions {
	readonly openTalk?: (talk: RecentListRow) => void;
	readonly setFoldOpen?: (fold: string, open: boolean) => void;
}

/** The section's key among the folds the person opened. */
export const TALKS_FOLD = "talks";

/** The section, or nothing when no agent said anything. */
export function renderHomeTalks(
	{ sources, rows }: HomeTalks,
	open: boolean,
	now: number,
	actions: HomeTalkActions,
): HTMLElement | undefined {
	if (rows.length === 0) return undefined;
	const waiting = recentWaiting(sources);
	const closed = Math.max(LEAST_SHOWN, Math.min(waiting, MOST_WAITING));
	const section = element("section", "home-cards talks");
	section.setAttribute("aria-label", t("home.talks.title"));
	section.append(groupHeading(t("home.talks.title"), waiting || undefined));
	for (const source of staleSources(sources))
		section.append(element("p", "talks__stale", staleText(source.label, source.readAtMs, now)));
	const list = element("ul", "talks__list");
	list.append(...(open ? rows : rows.slice(0, closed)).map((each) => renderRow(each, now, actions)));
	section.append(list);
	if (rows.length > closed) {
		const all = element(
			"button",
			"talks__all",
			open ? t("home.talks.less") : t("home.talks.all", { n: rows.length }),
		);
		all.type = "button";
		all.setAttribute("aria-expanded", String(open));
		all.addEventListener("click", () => actions.setFoldOpen?.(TALKS_FOLD, !open));
		section.append(all);
	}
	return section;
}

function renderRow({ talk, agent }: HomeTalk, now: number, actions: HomeTalkActions): HTMLElement {
	const { row } = talk;
	const party = recentAgent(row);
	const waits = waitsForPerson(row);
	const item = element("li", waits ? "talks__row talks__row--waits" : "talks__row");
	item.dataset.talk = talk.key;
	const button = element("button", "talks__open");
	button.type = "button";
	const lead = element("span", "session-row__lead");
	const provider = agent?.provider ?? agent?.row.source.session.provider_id;
	// An agent home no longer lists has no mark of its own.
	lead.append(provider ? providerGlyph(provider) : glyph(iconMessage, 16));
	// A message that waits wears the mark of an agent that waits for the
	// person; any other row, its agent's own.
	const state = waits ? "input" : agent && homeRowDisplayState(agent);
	if (state && AGENT_STATUS_MARK[state].onGlyph) {
		const badge = agentDot(state, { decorative: waits });
		badge.classList.add("session-row__badge");
		lead.append(badge);
	}
	const head = element("span", "talks__head");
	head.append(element("span", "talks__agent", party?.name ?? t("talk.agent")));
	if (row.newest.files > 0) head.append(filesSign(row.newest.files));
	const when = element("span", "talks__when");
	// A server's rows name it, so they are told apart from this computer's,
	// whose own rows say only when. A long name gives way; the time stays whole.
	if (isServer(talk.source.id)) when.append(element("span", "talks__where", talk.source.label), " · ");
	when.append(relativeTime(row.newest.atMs, now));
	head.append(when);
	const body = element("span", "talks__body");
	const { text } = row.newest;
	// One paragraph, as a list shows it.
	body.append(head, withMessageLang(element("span", "talks__words", text.replace(/\s+/g, " ")), text));
	if (waits) body.append(element("span", "talks__spoken", t(waitText(row.asking ?? 0, row.unread), { n: row.unread })));
	button.append(lead, body);
	button.addEventListener("click", () => actions.openTalk?.(talk));
	item.append(button);
	return item;
}

/** What the orange mark says, for a screen reader. */
function waitText(asking: number, unread: number): string {
	if (asking > 0) return "home.talks.asks";
	return unread === 1 ? "home.talks.unread.one" : "home.talks.unread.other";
}

function filesSign(files: number): HTMLElement {
	const sign = element("span", "talks__files");
	sign.setAttribute("role", "img");
	sign.setAttribute("aria-label", t(files === 1 ? "home.talks.files.one" : "home.talks.files.other", { n: files }));
	sign.append(glyph(iconFile, 12));
	return sign;
}
