/**
 * The question whether to bring a cloud agent's changes here, in the agent's
 * conversation in Work (#4429): a card above the box, with the words and
 * answers of the row in the agent's own chat (`cloudChanges.ts`). An answer
 * in one counts in the other. A yes here is a message in this conversation:
 * the agent's answer returns only to where the message came from.
 *
 * It is an offer: the agent doesn't wait for it, so the Work list says
 * nothing of it. Which agent the conversation is with is the list's. Its
 * timeline is read once each time the agent comes to rest while the
 * conversation is shown.
 */

import { newActionId } from "./actionId";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { type CloudAnswers, cloudAnswers, pushMessage, questionKey, waitingChanges } from "./cloudChanges";
import { element } from "./dom";
import type { HomeRow } from "./homeProjection";
import { t } from "./i18n";
import type { ipc } from "./ipc";
import { createRequestPresses } from "./requestPress";
import type { TalkController } from "./talkViewOptions";

/** The newest rows are enough: the question stands on the last ones. */
const ROWS = 10;

type AgentRow = Pick<HomeRow, "row" | "displayState" | "provider" | "activityAt">;

export interface TalkCloudPort {
	/** The conversation's agent as home lists it now. */
	readonly agent: () => AgentRow | undefined;
	readonly read: typeof ipc.hubAgentChatTimeline;
	/** Posts the person's message into the conversation (`TalkController.post`),
	 * so it and the agent's answer stand there. */
	readonly post: TalkController["post"];
	/** The card came, changed or went. */
	readonly changed: () => void;
	readonly storage: Pick<Storage, "getItem" | "setItem">;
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
}

export function createTalkCloud(port: TalkCloudPort): TalkCloud {
	const presses = createRequestPresses();
	/** What was read, of the agent as it was listed then. */
	let seen: { readonly at: string; readonly agent: Agent; timeline?: AgentChatTimeline } | undefined;
	/** Why the last yes didn't go, and which question it answered. */
	let problem: { readonly key: string; readonly why: string } | undefined;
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
			agent: { hubId: source.hubId, target: { boxId, agentId } },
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

	const keyOf = ({ agent, changes }: NonNullable<ReturnType<typeof question>>) =>
		JSON.stringify([agent.hubId, agent.target.agentId, changes.sequence]);

	async function bring(open: NonNullable<ReturnType<typeof question>>): Promise<void> {
		const { answers, changes } = open;
		problem = undefined;
		const id = answers.press(changes, newActionId);
		port.changed();
		const failed = await port.post(pushMessage(changes), id);
		answers.settle(changes, { state: !failed ? "done" : failed.unsure ? "unknown" : "refused" });
		if (disposed) return;
		problem = failed && { key: keyOf(open), why: failed.why };
		port.changed();
	}

	return {
		follow(shown) {
			const now = resting();
			if (!now) {
				if (!seen) return;
				seen = undefined;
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
			const key = keyOf(open);
			presses.place([key]);
			const card = element("li", "needs-you__card talk-ask talk-ask--offer");
			card.dataset.cloudChanges = "";
			card.append(element("p", undefined, t(questionKey(open.changes))));
			if (problem?.key === key) {
				const why = element("p", "needs-you__problem", problem.why);
				why.setAttribute("role", "alert");
				card.append(why);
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
