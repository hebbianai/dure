/**
 * What a tap on a phone alert does, and a press on its actions while the
 * answer needs the app: it opens the alert's agent, the conversation its
 * message is in, the conversation in which its agent asks what the alert is
 * about, or the approval sheet. What the alert names is looked for in
 * what home lists (`pushActivation.ts`), and once more after a fresh read.
 */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import type { RecentListRow } from "@/lib/team/recentConversations";
import type { SessionSource, UnifiedRow, UnifiedSource } from "./allSessions";
import { sendChatAction } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { homeRows, type NeedsYouCard, openRequests } from "./homeProjection";
import { accountId } from "./hostAccounts";
import { OWN_BOX } from "./hostListing";
import { t } from "./i18n";
import { ipc } from "./ipc";
import { agentBox, putBack, type Unsent } from "./personalKept";
import { activatedApproval, activatedRow, type PushActivation, saidTheWhole } from "./pushActivation";
import { askingTalk, type WorkListing, workNow } from "./talkAsk";

/** What of the app a tap reads and moves. */
interface AlertTapsApp {
	/** What home lists: the agents, where they wait on the person, and their
	 * conversations with them. */
	readonly listing: () => WorkListing;
	readonly rows: () => readonly UnifiedRow[];
	/** Reads every computer's listing again. */
	readonly readHubs: () => Promise<unknown>;
	/** The screen that is up: another one means that the person moved on. */
	readonly screen: () => {
		readonly kind: string;
		readonly source?: SessionSource;
		readonly session?: { readonly session_id: string };
	} | undefined;
	readonly openWork: () => void;
	readonly openAgent: (source: UnifiedSource) => Promise<void>;
	readonly restoreChatReply: () => void;
	readonly restoreTerminalReply: () => void;
	/** The conversation as its computer lists it, or none. */
	readonly talk: (hubId: string, conversation: string) => Promise<RecentListRow | undefined>;
	readonly openTalk: (talk: RecentListRow) => void;
	/** Puts an answer that was not sent back into its conversation's field. */
	readonly putBack: (hubId: string, conversation: string, unsent: Unsent) => void;
	/** Answers through the card, past the approval sheet. */
	readonly answer: (card: NeedsYouCard, choice: AgentApprovalChoice) => Promise<void>;
	readonly say: (banner: string) => void;
}

/** @returns what the app does with each tap. It does nothing once the app is
 * gone, which `screen` says by `undefined`. */
export function createAlertTaps(approvalGate: () => ApprovalGate, app: AlertTapsApp): (activation: PushActivation) => Promise<void> {
	/** Taps so far. */
	let taps = 0;

	function shows({ hub, sessionId, chatAnswer }: PushActivation, target?: Extract<UnifiedSource, { kind: "hub" }>): boolean {
		const screen = app.screen();
		const chat = chatAnswer || target?.session.agent_chat;
		return screen?.kind === (chat ? "agent-chat" : "terminal") && screen.source?.kind === "hub"
			&& screen.source.id === (target?.hubId ?? hub) && screen.session?.session_id === sessionId
			&& (!target || screen.source.boxId === target.session.box_id);
	}

	/** What `find` finds now, or else after one fresh read. `undefined` where the
	 * person moved on meanwhile, `null` where there is none. */
	async function look<T>(find: () => T | undefined | Promise<T | undefined>): Promise<T | null | undefined> {
		const screen = app.screen();
		const here = () => screen !== undefined && app.screen() === screen;
		let found = await find();
		if (found === undefined && here()) {
			await app.readHubs();
			if (here()) found = await find();
		}
		return here() ? (found ?? null) : undefined;
	}

	/**
	 * Its agent opens as a tap on its row would. An agent that asks the person
	 * for an approval or an answer, in a conversation with them, opens on that
	 * conversation, with what it asks above the box (#3113), and so does a
	 * terminal agent at its limit, whose account is switched there (#4708): the
	 * alert names no kind, so what the agent waits on now decides. One no paired
	 * computer lists leaves the phone where it is, with the reason.
	 */
	async function openAgent(activation: PushActivation): Promise<void> {
		const tap = taps;
		if (activation.unsent) {
			// Both pairings of a reinstalled Host share the account's box. An open
			// screen knows its place even while the listing is unavailable.
			const place = accountId(activation.hub, app.listing().held?.hubs);
			const screen = app.screen();
			const source = screen?.source;
			const here = screen?.session?.session_id === activation.sessionId && source?.kind === "hub" &&
				source.boxId === OWN_BOX && (source.id === activation.hub || source.place === place);
			const openPlace = here ? source.place : undefined;
			putBack(localStorage, openPlace ?? place, agentBox(activation.sessionId), activation.unsent);
			if (here) {
				if (screen.kind === "agent-chat") return app.restoreChatReply();
				if (screen.kind === "terminal") return app.restoreTerminalReply();
			}
		} else if (shows(activation)) return;
		const row = await look(() => activatedRow(app.rows(), activation, app.listing()));
		if (tap !== taps) return;
		if (row === null) app.say(t("notifications.push.open.unavailable"));
		if (!row) return;
		if (activation.unsent && row.source.kind === "hub") {
			if (!shows(activation, row.source)) await app.openAgent(row.source);
			if (tap !== taps || !shows(activation, row.source)) return;
			if (row.source.session.agent_chat) app.restoreChatReply();
			else app.restoreTerminalReply();
			return;
		}
		const talk = askingTalk(workNow(app.listing()), row.key);
		if (talk) app.openTalk(talk);
		else app.openAgent(row.source);
	}

	/**
	 * The conversation opens as a tap on its row would, with an answer that did
	 * not get there in its field, unless another alert was tapped meanwhile. The
	 * agent opens instead where its computer lists no such conversation.
	 */
	async function openTalk(activation: PushActivation, talk: NonNullable<PushActivation["talk"]>): Promise<void> {
		const { hub } = activation;
		const tap = taps;
		if (talk.unsent) app.putBack(hub, talk.conversation, talk.unsent);
		const row = await look(() => app.talk(hub, talk.conversation));
		if (tap !== taps) return;
		if (row) app.openTalk(row);
		else if (row === null) await openAgent(activation);
	}

	/**
	 * Allow once or Deny pressed on an alert while approvals need Face ID: the
	 * app opened, and the answer goes through that approval's Needs you card,
	 * past the same sheet. One that was answered or replaced meanwhile is not
	 * answered, and the phone says so. Allow once on an alert that did not say
	 * the whole request opens the agent instead, as a tap does.
	 */
	async function answer(activation: PushActivation, press: NonNullable<PushActivation["answer"]>): Promise<void> {
		const card = await look(() => {
			const listing = app.listing();
			return activatedApproval(openRequests(homeRows(listing).rows), activation, listing);
		});
		if (card === undefined) return;
		if (!card?.approval) app.say(t("notifications.push.answer.gone"));
		else if (press.choice === "approve" && !saidTheWhole(press, card.approval.request)) await openAgent(activation);
		else await app.answer(card, press.choice);
	}

	async function answerChat(activation: PushActivation, press: NonNullable<PushActivation["chatAnswer"]>) {
		if (app.screen() === undefined) return;
		const tap = taps;
		const row = await look(() => activatedRow(app.rows(), activation, app.listing()));
		if (tap !== taps || row === undefined) return;
		if (row?.source.kind !== "hub" || !row.source.session.agent_chat) {
			app.say(t("notifications.push.answer.gone"));
			return;
		}
		const before = app.screen();
		const here = () => {
			const screen = app.screen();
			return tap === taps && screen !== undefined && (screen === before || shows(activation));
		};
		if (!shows(activation)) app.openAgent(row.source);
		if (!row.source.reachable) {
			app.say(t("notifications.push.answer.failed"));
			return;
		}
		try {
			const checked = await ipc.prepareChatAlert(activation.hub, activation.sessionId, press);
			if (!here()) return;
			if (
				!checked ||
				checked.agentId !== activation.sessionId ||
				checked.boxId !== row.source.session.box_id ||
				checked.requestId !== press.approval.requestId ||
				checked.expectedInteractionSessionId !== press.approval.interactionSessionId ||
				checked.answer.kind !== "permission" ||
				checked.answer.allow !== (press.choice === "approve")
			) {
				app.say(t("notifications.push.answer.gone"));
				return;
			}
			const { agentId, boxId, ...action } = checked;
			const result = await sendChatAction(approvalGate, {
				hubId: activation.hub,
				target: { agentId, boxId },
				terminalEpoch: row.source.session.terminal_epoch,
			}, action);
			if (result?.state === "done") void app.readHubs();
			else if (result?.state === "refused") {
				const gone = result.code === "request_not_found" || result.code === "agent_not_found";
				app.say(t(gone ? "notifications.push.answer.gone" : "notifications.push.answer.failed"));
			} else if (result) app.say(t("agentChat.uncertain"));
		} catch {
			if (here()) app.say(t("notifications.push.answer.failed"));
		}
	}

	return async (activation) => {
		taps += 1;
		if (activation.openWork && app.screen() !== undefined) app.openWork();
		else if (activation.chatAnswer) await answerChat(activation, activation.chatAnswer);
		else if (activation.answer) await answer(activation, activation.answer);
		else if (activation.talk) await openTalk(activation, activation.talk);
		else await openAgent(activation);
	};
}
