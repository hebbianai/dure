/**
 * Pending requests of waiting chat-owned agents on Home / Work (#2471).
 *
 * Reads the timeline (`limit: 1`) only for chat-owned agents that currently
 * wait for an approval or an answer, and answers them in place through the
 * shared `sendAgentChatAnswer` module — passing permission answers through the
 * same Face ID approval gate as terminal approvals.
 */

import { newActionId } from "./actionId";
import { canAllowPermission, type ChatRequestAnswer, sendAgentChatAnswer } from "./agentChatPending";
import type { AgentChatAnswer, AgentChatPending } from "./agentChatPendingWire";
import { sendChatAction } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { isCommandError } from "./commandError";
import type { NeedsYouCard } from "./homeProjection";
import type { ipc } from "./ipc";
import { needsYouKey, rowRequestKey } from "./workWaits";

/** Pending requests read for waiting chat-owned agents, keyed by `HomeRow.row.key`. */
type HomeChatPending = Readonly<Record<string, readonly AgentChatPending[]>>;

/** Latest answers to chat-owned agent requests, keyed by `needsYouKey`. */
type HomeChatAnswers = Readonly<Record<string, ChatRequestAnswer>>;

/** Refusals where asking again on the next poll is useful. */
const RETRYABLE_REFUSALS: ReadonlySet<string> = new Set(["unavailable", "probe_timeout"]);

/** Errors that mean this computer cannot serve chat timelines at all. */
const PERMANENT_ERRORS: ReadonlySet<string> = new Set([
	"agent_chat_desktop_outdated",
	"conversation_version_unsupported",
]);

type WaitingChatCard = NeedsYouCard & {
	readonly view: NeedsYouCard["view"] & {
		readonly row: NeedsYouCard["view"]["row"] & {
			readonly source: Extract<NeedsYouCard["view"]["row"]["source"], { kind: "hub" }>;
		};
	};
};

function isWaitingChatCard(card: NeedsYouCard): card is WaitingChatCard {
	const { source } = card.view.row;
	return (
		source.kind === "hub" &&
		source.reachable &&
		source.session.agent_chat === true &&
		(card.status.kind === "approval" || card.status.kind === "input")
	);
}

function observedOf(card: WaitingChatCard): string {
	const { source } = card.view.row;
	return JSON.stringify([
		source.hubId,
		source.session.box_id,
		source.session.session_id,
		source.session.terminal_epoch,
		card.status.kind,
		card.view.activityAt ?? null,
	]);
}

interface Entry {
	card: WaitingChatCard;
	observed: string;
	/** Catalog snapshot for which a definitive read landed. */
	settled?: string;
	pending: readonly AgentChatPending[];
	reading: boolean;
	/** A fresh read was requested while one was already in flight. */
	again: boolean;
}

export interface HomeChatRequestsPort {
	readonly read: typeof ipc.hubAgentChatTimeline;
	readonly approvalGate: () => ApprovalGate;
	readonly changed: () => void;
	readonly readAgain: () => void;
	readonly actionId?: () => string;
}

export interface HomeChatRequests {
	/** Observe the current Needs you cards; fetches timelines only for waiting Chat agents. */
	observe(cards: readonly NeedsYouCard[]): void;
	pending(): HomeChatPending;
	answers(): HomeChatAnswers;
	answer(card: NeedsYouCard, requestId: string, value: AgentChatAnswer): Promise<boolean>;
	dispose(): void;
}

export function createHomeChatRequests(port: HomeChatRequestsPort): HomeChatRequests {
	const entries = new Map<string, Entry>();
	let answers: HomeChatAnswers = {};
	const actionId = port.actionId ?? newActionId;
	let disposed = false;

	const pending = (): HomeChatPending => {
		const out: Record<string, readonly AgentChatPending[]> = {};
		for (const [key, entry] of entries) {
			if (entry.pending.length > 0) out[key] = entry.pending;
		}
		return out;
	};

	/** Whether this phone answered one of `list`, and the answer landed or was
	 * refused: its card then stays as it is until the catalog moves on. */
	const hasAnswer = (card: WaitingChatCard, list: readonly AgentChatPending[]): boolean =>
		list.some((item) => {
			const current = answers[rowRequestKey(card.view.row, item.request_id)];
			return current?.requestId === item.request_id && current.state !== "sending";
		});

	function read(rowKey: string, entry: Entry): void {
		const { source } = entry.card.view.row;
		const asked = entry.observed;
		entry.reading = true;
		const target = { boxId: source.session.box_id, agentId: source.session.session_id };
		void port.read(source.hubId, target, undefined, 1).then(
			(result) => {
				if (disposed || entries.get(rowKey) !== entry) return;
				entry.reading = false;
				if (result.outcome === "timeline" && result.timeline) {
					const next = result.timeline.pending;
					// If we already answered the only pending request and the catalog has not
					// refreshed yet, keep the answered entry: a landed one's bare card does not
					// flash back, and a refused one's card keeps its reason.
					const keepAnswered = next.length === 0 && entry.observed === asked && hasAnswer(entry.card, entry.pending);
					if (!keepAnswered) {
						const changed = JSON.stringify(entry.pending) !== JSON.stringify(next);
						entry.pending = next;
						entry.settled = next.length > 0 ? asked : undefined;
						if (changed) port.changed();
					} else {
						entry.settled = asked;
					}
				} else if (result.outcome === "refused" && !RETRYABLE_REFUSALS.has(result.code ?? "")) {
					entry.settled = asked;
				}
				if (entry.again || (entry.observed !== asked && entry.settled !== entry.observed)) {
					entry.again = false;
					read(rowKey, entry);
				}
			},
			(error) => {
				if (disposed || entries.get(rowKey) !== entry) return;
				entry.reading = false;
				const code = isCommandError(error) ? error.code : "";
				if (PERMANENT_ERRORS.has(code)) entry.settled = asked;
				if (entry.again) {
					entry.again = false;
					read(rowKey, entry);
				}
			},
		);
	}

	/** Reads the row's requests again after an answer, now or once the read under way ends. */
	function reread(rowKey: string): void {
		const entry = entries.get(rowKey);
		if (!entry) return;
		entry.settled = undefined;
		if (entry.reading) entry.again = true;
		else read(rowKey, entry);
	}

	return {
		observe(cards) {
			if (disposed) return;
			const waiting = cards.filter(isWaitingChatCard);
			const active = new Set(waiting.map((card) => card.view.row.key));
			for (const [rowKey] of entries) {
				if (!active.has(rowKey)) entries.delete(rowKey);
			}
			for (const card of waiting) {
				const rowKey = card.view.row.key;
				const observed = observedOf(card);
				const existing = entries.get(rowKey);
				if (!existing) {
					const entry: Entry = { card, observed, pending: [], reading: false, again: false };
					entries.set(rowKey, entry);
					read(rowKey, entry);
				} else {
					existing.card = card;
					existing.observed = observed;
					if (!existing.reading && existing.settled !== observed) read(rowKey, existing);
				}
			}
		},

		pending,
		answers: () => answers,

		async answer(card, requestId, value) {
			const { source } = card.view.row;
			if (source.kind !== "hub" || source.session.agent_chat !== true) return false;
			const key = needsYouKey(card);
			const previous = answers[key]?.requestId === requestId ? answers[key] : undefined;
			if (
				value.kind === "permission" &&
				value.allow &&
				!(
					card.chatRequest?.kind === "permission" &&
					card.chatRequest.pending.request_id === requestId &&
					canAllowPermission(card.chatRequest.rules, previous?.answerOnComputer === true)
				)
			) {
				return false;
			}
			if (answers[key]?.state === "sending") return false;
			const settle = (next: ChatRequestAnswer | undefined) => {
				const { [key]: _old, ...others } = answers;
				answers = next ? { ...others, [key]: next } : others;
				if (!disposed) port.changed();
			};
			settle({
				requestId,
				state: "sending",
				...(previous?.answerOnComputer
					? {
							answerOnComputer: true as const,
							...(previous.problem ? { problem: previous.problem } : {}),
						}
					: {}),
			});
			const agent = {
				hubId: source.hubId,
				target: { boxId: source.session.box_id, agentId: source.session.session_id },
				terminalEpoch: source.session.terminal_epoch,
			};
			const outcome = await sendAgentChatAnswer(requestId, value, {
				act: (action) => sendChatAction(port.approvalGate, agent, action),
				actionId,
			});
			if (disposed) return false;
			if (outcome.state === "cancelled") {
				settle(previous?.answerOnComputer ? previous : undefined);
				return false;
			}
			if (outcome.state === "failed") {
				const answerOnComputer = outcome.answerOnComputer || previous?.answerOnComputer;
				settle({
					requestId,
					state: "failed",
					problem: outcome.notice,
					...(answerOnComputer ? { answerOnComputer: true as const } : {}),
				});
				// It may have been answered elsewhere, with another one waiting now.
				reread(card.view.row.key);
				return false;
			}
			settle({ requestId, state: "sent" });
			port.readAgain();
			reread(card.view.row.key);
			return true;
		},

		dispose() {
			disposed = true;
			entries.clear();
		},
	};
}
