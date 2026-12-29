/** The pages of a Work conversation, starting at a selected message or at the end. */
import { readHostAnswer, type TeamMessagePage, type TeamRange } from "@/lib/team/client/contract";
import type { MessageWindow } from "@/lib/team/client/workspaceState";
import { type PrincipalId, suggestedReplyMessage, type TeamMessage } from "@/lib/team/teamModel";
import type { ChatFrame } from "./chatFrame";
import { element } from "./dom";
import { t } from "./i18n";
import { readPersonal, talkAgent } from "./personalCommands";
import type { TalkViewOptions } from "./talkViewOptions";

/** How many messages one read asks for. */
export const TIMELINE_PAGE_SIZE = 50;

export function createTalkTimeline(options: TalkViewOptions, others: ReadonlySet<PrincipalId>) {
	let match = options.match;
	let jumped = false;
	let latest: HTMLButtonElement | undefined;
	/** What the last read asked for (`options.reads`). */
	let reads: readonly string[] | undefined;

	/** Replies in a thread, by their ids. A phone's post can't name a thread. */
	const threaded = new Set<string>();
	const { row } = options;
	const agent = talkAgent(row);
	// The opening row can be behind a live page, or ahead of a cached one.
	let newest = "newest" in row ? row.newest.seq : 0;
	const readPage = (answer: unknown): TeamMessagePage | undefined => {
		const read = readHostAnswer(answer, (message) => (others.has(message.author) ? "agent" : "local"));
		if (!("answer" in read) || read.answer !== "messages") return undefined;
		for (const { id, seq, threadRoot } of read.messages) {
			if (threadRoot !== undefined) threaded.add(id);
			newest = Math.max(newest, seq);
		}
		newest = Math.max(newest, read.missing ?? 0);
		// A conversation with one agent has no threads: a reply is one more message.
		return { ...read, messages: read.messages.map(({ threadRoot: _, ...message }) => message) };
	};

	async function ask(range: TeamRange): Promise<{ page: TeamMessagePage; answer: unknown } | undefined> {
		try {
			// A previous version must stand in its place when search found it.
			reads = match === undefined ? options.reads?.() : undefined;
			const outcome = await options.query({
				read: "timeline",
				conversation: options.row.conversation,
				range,
				limit: TIMELINE_PAGE_SIZE,
				...(reads ? { reads } : {}),
			});
			const said = readPersonal<unknown>(outcome, (document) => document.answer);
			const page = readPage(said);
			return page && { page, answer: said };
		} catch {
			return undefined;
		}
	}

	function leaveMatch(): void {
		match = undefined;
		latest?.remove();
	}

	return {
		ask,
		threaded,
		keptPage: match === undefined && options.kept ? readPage(options.kept.answer) : undefined,
		get match() { return match; },
		get newestSeq() { return match === undefined ? newest : undefined; },
		leaveMatch,
		suggestions(page: MessageWindow | undefined) {
			if (match !== undefined || !page?.atLatest || row.kind !== "dm" || agent?.kind !== "agent" || agent.here === false) return undefined;
			const last = page.messages[page.messages.length - 1];
			if (last && threaded.has(last.id)) return undefined;
			return suggestedReplyMessage(page.messages, agent.principal, newest);
		},
		featuresChanged: () => match === undefined && options.reads?.()?.join() !== reads?.join(),
		range(waiting?: TeamMessage): "latest" | { after: number } {
			// Keep ten earlier messages in view, even when the newest page is far away.
			if (match !== undefined) return { after: Math.max(0, match - 11) };
			return waiting ? { after: waiting.seq - 1 } : "latest";
		},
		attach(frame: ChatFrame, refresh: () => void) {
			if (match === undefined) return;
			latest = element("button", "agent-chat__older talk__latest", t("talk.match.latest"));
			latest.type = "button";
			latest.addEventListener("click", () => {
				leaveMatch();
				frame.pin();
				refresh();
			});
			frame.scroll.after(latest);
		},
		reveal(frame: ChatFrame) {
			if (match === undefined || jumped || !frame.list.querySelector(".talk__match")) return;
			jumped = true;
			frame.goTo(match);
			frame.stay();
		},
	};
}
