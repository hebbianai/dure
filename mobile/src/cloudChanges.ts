/**
 * Where a cloud agent's turn left its changes, as the desktop chat draws it
 * (`ChatCloudBranch`, #4429): the branch that has them, or the question
 * whether to bring them out of the cloud. A yes is the person's message to the
 * agent, which pushes them; the computer then fetches the branch by itself.
 */

import { addressWarning, withoutUnpushed } from "@/lib/agents/chat/cloudResult";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import iconGitBranch from "./assets/icon-git-branch.svg";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import type { AgentChatActionAnswer } from "./ipc";
import type { RequestPresses } from "./requestPress";

type CloudChanges = Extract<AgentChatItem, { kind: "cloud_changes" }>;

/** Where this phone keeps the questions that got Not now, by agent. */
const KEY = "dure.chat.cloudNotNow";
/** The agents it remembers one for, the latest last. */
const KEPT = 100;

/** What the person answered in one agent's conversation. */
export interface CloudAnswers {
	/** The question about `changes` got its answer, or one is on its way. */
	has(changes: CloudChanges): boolean;
	notNow(changes: CloudChanges): void;
	/** A yes sets off: the message it sends. It is the last press's own, word
	 * for word, while nobody knows whether that one arrived, so none goes twice. */
	press(changes: CloudChanges, newId: () => string): CloudPress;
	/** The computer's answer to that message, or none. */
	settle(changes: CloudChanges, answer: Pick<AgentChatActionAnswer, "state" | "code"> | undefined): void;
}

/** The person's message that asks the agent to push, and the ID it goes under.
 * The computer takes an ID with other words for another message. */
interface CloudPress {
	readonly id: string;
	readonly text: string;
}

/** `unsure`: one press got no answer, so the message may have arrived. */
interface Answer {
	readonly mark: string;
	readonly press?: CloudPress;
	readonly holds: boolean;
	readonly unsure: boolean;
}

/** The latest answer of each agent while the app runs: a chat that is left
 * and opened again finds the press it left. */
const answers = new Map<string, Answer>();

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

export function cloudAnswers(
	storage: Pick<Storage, "getItem" | "setItem">,
	agent: { readonly hubId: string; readonly agentId: string },
): CloudAnswers {
	const key = JSON.stringify([agent.hubId, agent.agentId]);
	const mark = ({ sequence, branch }: CloudChanges) => JSON.stringify([sequence, branch]);
	const latest = (changes: CloudChanges) => {
		const answer = answers.get(key);
		return answer?.mark === mark(changes) ? answer : undefined;
	};
	return {
		has: (changes) =>
			latest(changes)?.holds === true ||
			keptNotNow(storage).some(([kept, on]) => kept === key && on === mark(changes)),
		notNow(changes) {
			answers.set(key, { mark: mark(changes), holds: true, unsure: false });
			const others = keptNotNow(storage).filter(([kept]) => kept !== key);
			try {
				storage.setItem(KEY, JSON.stringify([...others, [key, mark(changes)]].slice(-KEPT)));
			} catch {
				// Full or blocked: it is asked again once the app starts anew.
			}
		},
		press(changes, newId) {
			const last = latest(changes);
			const press = last?.press ?? { id: newId(), text: pushMessage(changes) };
			answers.set(key, { mark: mark(changes), press, holds: true, unsure: last?.unsure === true });
			return press;
		},
		settle(changes, answer) {
			const pressed = latest(changes);
			if (!pressed?.press || answer?.state === "done") return;
			const refused = answer?.state === "refused";
			// The computer keeps a refusal of the message itself under its ID. Any
			// other says nothing of a press before this one.
			const over = refused && (answer.code === "rejected" || !pressed.unsure);
			answers.set(key, {
				mark: pressed.mark,
				...(over ? {} : { press: pressed.press }),
				holds: false,
				unsure: !over,
			});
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

/** The question about waiting `changes`, which says who would see the branch. */
export const questionKey = ({ seen_by }: CloudChanges): string => QUESTION[seen_by ?? "unknown"] ?? QUESTION.unknown;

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
	// No lookbehind: the oldest iOS the app runs on can't read one.
	(branch.match(/[^/]*\/|[^/]+/g) ?? []).forEach((part, at) => {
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
		const parts = [branchSentence(RESULT[changes.place], changes.branch)];
		const warning = addressWarning(changes.address_warning, t)?.join(" ");
		const under = warning ? element("span", "chat__cloud-warning", warning) : undefined;
		return foldedRow({ icon, parts, under, body: [] }, new Set(), "");
	}
	const copy = question ? questionKey(changes) : "chat.cloudChanges.stays";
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
