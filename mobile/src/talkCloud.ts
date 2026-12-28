/**
 * The question whether to bring a cloud agent's changes here, in the agent's
 * conversation in Work (#4429): a card above the box, with the words and
 * answers of the row in the agent's own chat (`cloudChanges.ts`). An answer
 * in one counts in the other.
 *
 * It is an offer: the agent doesn't wait for it, so the Work list says
 * nothing of it. Which agent the conversation is with is the list's. Its
 * timeline is read once each time the agent comes to rest while the
 * conversation is shown.
 */

import { actionError, actionNotice, type AgentChatNotice } from "./agentChat";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { sendChatAction } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { type CloudAnswers, cloudAnswers, pushMessage, questionKey, waitingChanges } from "./cloudChanges";
import { element } from "./dom";
import type { HomeRow } from "./homeProjection";
import { t } from "./i18n";
import { newActionId } from "./actionId";
import type { AgentChatAction, AgentChatActionAnswer, ipc } from "./ipc";
import { createRequestPresses } from "./requestPress";

/** The newest rows are enough: the question stands on the last ones. */
const ROWS = 10;

type AgentRow = Pick<HomeRow, "row" | "displayState" | "provider" | "activityAt">;

export interface TalkCloudPort {
	/** The conversation's agent as home lists it now. */
	readonly agent: () => AgentRow | undefined;
	readonly read: typeof ipc.hubAgentChatTimeline;
	readonly approvalGate: () => ApprovalGate;
	/** The card came, changed or went. */
	readonly changed: () => void;
	readonly storage: Pick<Storage, "getItem" | "setItem">;
	readonly act?: typeof sendChatAction;
}

export interface TalkCloud {
	/** Home's list may have changed, or the conversation is shown or not. */
	follow(shown: boolean): void;
	/** The card, or none while there is no question. */
	card(): HTMLElement | undefined;
	dispose(): void;
}

interface Agent {
	readonly hubId: string;
	readonly target: { readonly boxId: string; readonly agentId: string };
	readonly terminalEpoch: string;
}

export function createTalkCloud(port: TalkCloudPort): TalkCloud {
	const act = port.act ?? sendChatAction;
	const presses = createRequestPresses();
	/** What was read, of the agent as it was listed then. */
	let seen: { readonly at: string; readonly agent: Agent; timeline?: AgentChatTimeline } | undefined;
	let notice: AgentChatNotice | undefined;
	let disposed = false;

	/** The agent once it rests, where its computer can say more of it. */
	function resting(): { readonly at: string; readonly agent: Agent } | undefined {
		const view = port.agent();
		const source = view?.row.source;
		if (!view || source?.kind !== "hub" || !source.reachable || source.session.agent_chat !== true) return undefined;
		// Only Codex has a cloud whose changes wait for the person.
		if (view.provider !== "codex" || view.displayState === "working") return undefined;
		const { box_id: boxId, session_id: agentId, terminal_epoch: terminalEpoch } = source.session;
		return {
			at: JSON.stringify([source.hubId, boxId, agentId, terminalEpoch, view.displayState, view.activityAt ?? null]),
			agent: { hubId: source.hubId, target: { boxId, agentId }, terminalEpoch },
		};
	}

	const answersOf = ({ hubId, target: { agentId } }: Agent): CloudAnswers =>
		cloudAnswers(port.storage, { hubId, agentId });

	function question() {
		if (!seen?.timeline) return undefined;
		const { agent, timeline } = seen;
		const changes = waitingChanges(timeline);
		const answers = answersOf(agent);
		return changes && !answers.has(changes) ? { agent, answers, changes } : undefined;
	}

	async function bring({ agent, answers, changes }: NonNullable<ReturnType<typeof question>>): Promise<void> {
		notice = undefined;
		const action: AgentChatAction = {
			kind: "send", actionId: answers.press(changes, newActionId), text: pushMessage(changes),
		};
		port.changed();
		let answer: AgentChatActionAnswer | undefined;
		let failed: AgentChatNotice | undefined;
		try {
			answer = await act(port.approvalGate, agent, action);
			failed = answer && answer.state !== "done" ? actionNotice("send", answer) : undefined;
		} catch {
			failed = actionError("send");
		}
		answers.settle(changes, answer);
		if (disposed) return;
		notice = failed;
		port.changed();
	}

	return {
		follow(shown) {
			const now = resting();
			if (!now) {
				if (!seen) return;
				seen = undefined;
				notice = undefined;
				port.changed();
				return;
			}
			if (!shown || seen?.at === now.at) return;
			const reading: NonNullable<typeof seen> = { ...now };
			seen = reading;
			void port.read(now.agent.hubId, now.agent.target, undefined, ROWS).then(
				({ timeline }) => {
					if (disposed || seen !== reading) return;
					// Its computer was slow to say: the next list asks again.
					if (!timeline) seen = undefined;
					else {
						reading.timeline = timeline;
						port.changed();
					}
				},
				() => {
					if (seen === reading) seen = undefined;
				},
			);
		},
		card() {
			const open = question();
			if (!open) return undefined;
			const key = JSON.stringify([open.agent.hubId, open.agent.target.agentId, open.changes.sequence]);
			presses.place([key]);
			const card = element("li", "needs-you__card talk-ask talk-ask--offer");
			card.append(element("p", undefined, t(questionKey(open.changes))));
			if (notice) {
				const problem = element("p", "needs-you__problem", t(notice.key, notice.values));
				problem.setAttribute("role", "alert");
				card.append(problem);
			}
			const actions = element("div", "needs-you__actions");
			for (const [label, run] of [
				["chat.cloudChanges.notNow", () => {
					open.answers.notNow(open.changes);
					port.changed();
				}],
				["chat.cloudChanges.bring", () => void bring(open)],
			] as const) {
				const button = element("button", "needs-you__action", t(label));
				button.type = "button";
				presses.wire(button, key, () => false, run);
				actions.append(button);
			}
			card.append(actions);
			return card;
		},
		dispose() {
			disposed = true;
		},
	};
}
