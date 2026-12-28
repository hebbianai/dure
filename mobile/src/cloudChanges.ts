/**
 * Where a cloud agent's turn left its changes, as the desktop chat draws it
 * (`ChatCloudBranch`, #4429): the branch that has them, or the question
 * whether to bring them out of the cloud. A yes is the person's message to the
 * agent, which pushes them; the computer then fetches the branch by itself.
 */

import { withoutUnpushed } from "@/lib/agents/chat/cloudResult";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import iconGitBranch from "./assets/icon-git-branch.svg";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import type { RequestPresses } from "./requestPress";

type CloudChanges = Extract<AgentChatItem, { kind: "cloud_changes" }>;

/** Where this phone keeps the questions that got Not now, by agent. */
const KEY = "dure.chat.cloudNotNow";
/** The agents it remembers one for, the latest last. */
const KEPT = 100;

/** The question that got Not now in one agent's conversation. */
export interface CloudNotNow {
	is(changes: CloudChanges): boolean;
	keep(changes: CloudChanges): void;
}

function keptNotNow(storage: Pick<Storage, "getItem">): [string, string][] {
	try {
		const kept: unknown = JSON.parse(storage.getItem(KEY) ?? "[]");
		return Array.isArray(kept)
			? kept.filter((each): each is [string, string] =>
					Array.isArray(each) && typeof each[0] === "string" && typeof each[1] === "string")
			: [];
	} catch {
		return [];
	}
}

export function cloudNotNow(
	storage: Pick<Storage, "getItem" | "setItem">,
	agent: { readonly hubId: string; readonly agentId: string },
): CloudNotNow {
	const key = JSON.stringify([agent.hubId, agent.agentId]);
	const mark = ({ sequence, branch }: CloudChanges) => JSON.stringify([sequence, branch]);
	return {
		is: (changes) => keptNotNow(storage).some(([kept, on]) => kept === key && on === mark(changes)),
		keep(changes) {
			const others = keptNotNow(storage).filter(([kept]) => kept !== key);
			try {
				storage.setItem(KEY, JSON.stringify([...others, [key, mark(changes)]].slice(-KEPT)));
			} catch {
				// Full or blocked: it is asked again the next time.
			}
		},
	};
}

/** The changes that the conversation's newest turn left in the cloud, while
 * nothing came after them: a later turn is about something else. */
export function waitingChanges({ items, turn, queued }: AgentChatTimeline): CloudChanges | undefined {
	if (turn || queued.length > 0) return undefined;
	for (let at = items.length - 1; at >= 0; at -= 1) {
		const item = items[at];
		if (item.kind === "cloud_changes") return item.place === "waiting" && item.branch ? item : undefined;
		if (item.kind === "message" || item.kind === "tool") return undefined;
	}
	return undefined;
}

/** What asks the agent to push them, in the person's language. */
export const pushMessage = ({ branch }: CloudChanges): string => t("chat.cloudChanges.message", { branch });

/** `items` without the line that says a turn's changes were not pushed, where
 * Dure's own row says it below the answer. */
export function withoutUnpushedLines(items: readonly AgentChatItem[]): readonly AgentChatItem[] {
	const cut = new Map<AgentChatItem, string>();
	items.forEach((item, at) => {
		if (item.kind !== "cloud_changes" || item.place !== "waiting") return;
		const answer = items.slice(0, at).reverse().find((each) => each.kind === "message");
		if (answer?.kind === "message" && answer.role === "agent") cut.set(answer, withoutUnpushed(answer.text));
	});
	if (cut.size === 0) return items;
	return items.flatMap((item) => {
		const text = cut.get(item);
		if (text === undefined || item.kind !== "message") return [item];
		return text ? [{ ...item, text }] : [];
	});
}

const RESULT = {
	here: "chat.cloudChanges.here",
	not_fetched: "chat.cloudChanges.notFetched",
	different: "chat.cloudChanges.different",
	checked_out: "chat.cloudChanges.checkedOut",
	own_commits: "chat.cloudChanges.ownCommits",
} as const;

const QUESTION = {
	private: "chat.cloudChanges.ask",
	internal: "chat.cloudChanges.askInternal",
	public: "chat.cloudChanges.askPublic",
	unknown: "chat.cloudChanges.askUnknown",
} as const;

/** The answers while the question is open. `off`: no message can go now. */
export interface CloudQuestion {
	readonly off: boolean;
	readonly bring: () => void;
	readonly notNow: () => void;
}

/** `copy` with the branch in it, which breaks only after a "/". */
function branchSentence(copy: string, branch: string): HTMLElement {
	const [before, after = ""] = t(copy, { branch: "\u0000" }).split("\u0000");
	const name = element("span", "chat__branch");
	branch.split(/(?<=\/)/).forEach((part, at) => {
		if (at > 0) name.append(element("wbr"));
		name.append(element("span", undefined, part));
	});
	// The mark that ends the sentence stays with the name.
	const mark = /^\S*/.exec(after)?.[0] ?? "";
	(name.lastElementChild ?? name).append(mark);
	const sentence = element("span", "chat__summary-part");
	sentence.append(before, name, after.slice(mark.length));
	return sentence;
}

type KnownChanges = CloudChanges & { readonly place: "waiting" | keyof typeof RESULT };

/** Whether the row can say where they are. A later computer may know more places. */
export const knownPlace = (changes: CloudChanges): changes is KnownChanges =>
	changes.branch !== "" && (changes.place === "waiting" || Object.keys(RESULT).includes(changes.place));

export function cloudChangesRow(
	changes: KnownChanges,
	question: CloudQuestion | undefined,
	presses: RequestPresses,
): HTMLElement {
	const icon = glyph(iconGitBranch, 14, "chat__summary-icon");
	if (changes.place !== "waiting") {
		return foldedRow({ icon, parts: [branchSentence(RESULT[changes.place], changes.branch)], body: [] }, new Set(), "");
	}
	const copy = question ? (QUESTION[changes.seen_by ?? "unknown"] ?? QUESTION.unknown) : "chat.cloudChanges.stays";
	const parts = [element("span", "chat__summary-part", t(copy))];
	if (!question) return foldedRow({ icon, parts, body: [] }, new Set(), "");
	const key = `cloud:${changes.sequence}`;
	presses.place([key]);
	const actions = element("span", "chat__cloud-actions");
	for (const [label, off, run] of [
		["chat.cloudChanges.bring", question.off, question.bring],
		["chat.cloudChanges.notNow", false, question.notNow],
	] as const) {
		const button = element("button", "chat__meta-action", t(label));
		button.type = "button";
		presses.wire(button, key, () => off, run);
		actions.append(button);
	}
	const row = foldedRow({ icon, parts, under: actions, body: [] }, new Set(), "");
	row.classList.add("chat__cloud-question");
	return row;
}
