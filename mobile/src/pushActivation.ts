/**
 * A tap on a phone alert opens the agent it is about.
 *
 * The alert names the agent by the key the home list already finds rows by
 * (`agentSeatKey` on the computer), so opening it is a tap on that row: the
 * same row, through the same open path, as the list or a Needs you card.
 * Two computers can list an agent under the same key, so the row is the one
 * from the computer the alert came from. What a tap does with what is found
 * here is `alertTaps.ts`.
 */

import type {
	AgentApprovalChoice,
	AgentApprovalRequest,
} from "@/lib/agents/approvalRequest";
import { agentKey, heldAgentKey, type ListingInput, type UnifiedRow, sourceOpenable } from "./allSessions";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { type LimitAlertCopy, limitAlertCopy } from "./limitAlert";
import type { Unsent } from "./personalKept";

export interface ReturnedReply extends Unsent {
	readonly interactionSessionId?: string;
}

/** Rust `PushActivation`: the agent a tapped alert names. */
export interface PushActivation {
	/**
	 * The paired computer the alert came from (`hubId`). Alerts from any
	 * other computer never reach the screen.
	 */
	readonly hub: string;
	readonly sessionId: string;
	readonly openWork?: boolean;
	/** Only the phone's own delivery notice can return a draft. */
	readonly unsent?: ReturnedReply;
	/**
	 * Allow once or Deny, pressed on the alert while approvals need Face ID:
	 * the app opened so its approval sheet can ask.
	 */
	readonly answer?: {
		readonly choice: Extract<AgentApprovalChoice, "approve" | "deny">;
		readonly attentionId: string;
		readonly terminalEpoch: string;
		/** What the alert said (`saidTheWhole`). */
		readonly shown: string;
	};
	/** A press to check on the paired computer after opening the Chat. */
	readonly chatAnswer?: {
		readonly approval: { readonly interactionSessionId: string; readonly requestId: string };
		readonly choice: "approve" | "deny";
		readonly category: string;
		readonly shown: string;
	};
	/** The conversation a message's alert is about, which the tap opens. */
	readonly talk?: {
		readonly conversation: string;
		/** The answer typed on the alert that did not get there. */
		readonly unsent?: Unsent;
	};
}

/** Rust `AlertActions`: what the alert's actions need when no screen runs. */
export interface AlertActions {
	/** Face ID before an approval: the approval actions then open the app. */
	readonly ownerCheck: boolean;
	/** Alerts may name the agent and what it asks or said (`alertDetails`). */
	readonly details: boolean;
	readonly approve: string;
	readonly deny: string;
	/** What an approval alert says under a request it does not show all of. */
	readonly more: string;
	/** What the phone says when an answer from an alert did not land. */
	readonly failed: string;
	readonly gone: string;
	readonly unconfirmed: string;
	/** A turn failed, as distinct from an answer that could not be sent. */
	readonly turnFailed: string;
	/** A Chat turn ended without confirmation that the agent received its message. */
	readonly deliveryUnconfirmed: string;
	/** A finished turn's reply action, its send button and placeholder. */
	readonly reply: string;
	readonly send: string;
	readonly placeholder: string;
	/** What the phone says when a reply from an alert did not land. */
	readonly replyFailed: string;
	/** The same for an answer to an agent's message. */
	readonly answerFailed: string;
	/** The line naming the server a relayed notice came from, `{server}`
	 * where its name goes: the extension puts it in. */
	readonly via: string;
	readonly summaryOne: string;
	readonly summaryMany: string;
	readonly stoppedAgents: string;
	/** The title of a message from a command on a server, `{server}` where
	 * its name goes: the extension puts it in. */
	readonly serverCommandTitle: string;
	/** What a limit notice's alert says from its facts. */
	readonly limit: LimitAlertCopy;
}

interface AlertSettings {
	readonly approvalBiometric: boolean;
	readonly alertDetails: boolean;
}

/** Refresh the native mirror when settings or language change. Older shells
 * without this command keep their existing alert behavior. */
export async function syncAlertActions(settings: AlertSettings, write: (actions: AlertActions) => Promise<void>): Promise<void> {
	try {
		await write(alertActions(settings));
	} catch {
		return;
	}
}

function alertActions(settings: AlertSettings): AlertActions {
	return {
		ownerCheck: settings.approvalBiometric,
		details: settings.alertDetails,
		approve: t("home.needsYou.approve"),
		deny: t("home.needsYou.deny"),
		more: t("notifications.push.approvalMore"),
		failed: t("notifications.push.answer.failed"),
		gone: t("notifications.push.answer.gone"),
		unconfirmed: t("agentChat.uncertain"),
		turnFailed: t("notifications.push.turnFailed"),
		deliveryUnconfirmed: t("work.conversations.deliveryUnconfirmed"),
		reply: t("home.needsYou.reply"),
		send: t("chat.composer.send"),
		placeholder: t("chat.composer.placeholder"),
		replyFailed: t("notifications.push.reply.failed"),
		answerFailed: t("notifications.push.message.failed"),
		via: t("notifications.push.messageVia"),
		summaryOne: t("notifications.push.summaryOne"),
		summaryMany: t("notifications.push.summaryMany"),
		stoppedAgents: t("notifications.push.stoppedAgents"),
		serverCommandTitle: t("notifications.push.serverCommandTitle"),
		limit: limitAlertCopy(),
	};
}

/**
 * The row a tap opens. A Chat press opens the listed agent even offline,
 * so a failed check can say why the answer could not be sent there.
 */
export function activatedRow(
	rows: readonly UnifiedRow[],
	activation: PushActivation,
	listing: ListingInput,
): UnifiedRow | undefined {
	const agent = alertedAgent(activation, listing);
	return rows.find((row) => agent(row) && (sourceOpenable(row.source) ||
		((activation.chatAnswer || activation.unsent) && row.source.kind === "hub" && row.source.session.agent_chat)));
}

/**
 * Whether a row is the alerted agent: on the alerting computer, or for an
 * agent on a full Host's account, whichever hub its row came from. The Host's
 * own hub and a computer both alert for such an agent, and home lists one row
 * of it (`hostListing.ts`).
 */
function alertedAgent(
	{ hub, sessionId }: PushActivation,
	listing: ListingInput,
): (row: UnifiedRow) => boolean {
	const held = heldAgentKey(listing, hub, sessionId);
	return (row) =>
		row.sessionId === sessionId &&
		row.source.kind === "hub" &&
		(row.source.hubId === hub || (held !== undefined && agentKey(row.source) === held));
}

/**
 * The request an alert's action answers: that agent, waiting on that
 * very approval of that very process. None once it was answered or replaced,
 * so a late press never answers a newer request.
 */
export function activatedApproval(
	cards: readonly NeedsYouCard[],
	activation: PushActivation,
	listing: ListingInput,
): NeedsYouCard | undefined {
	const answer = activation.answer;
	if (!answer) return undefined;
	const agent = alertedAgent(activation, listing);
	return cards.find(
		(card) =>
			agent(card.view.row) &&
			card.approval?.attentionId === answer.attentionId &&
			card.view.row.source.session.terminal_epoch === answer.terminalEpoch &&
			card.approval.request.choices.includes(answer.choice),
	);
}

/**
 * The alert said the whole of this request, so its Allow once may answer it.
 * The computer vouches that the tool and the summary are the whole request
 * (`SessionApprovalRequest` in dure-hub-protocol), and the alert said exactly
 * those (`alert_line.rs`).
 */
export function saidTheWhole(
	answer: NonNullable<PushActivation["answer"]>,
	request: AgentApprovalRequest,
): boolean {
	return (
		request.whole === true &&
		request.summary !== undefined &&
		answer.shown === `${request.toolName}: ${request.summary}`
	);
}
