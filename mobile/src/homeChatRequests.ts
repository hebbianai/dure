/**
 * What waiting chat-owned agents ask on Home / Work (#2471), and what those
 * in error stopped on (#4290).
 *
 * Reads the timeline only for chat-owned agents that currently wait for an
 * approval or an answer (`limit: 1`) or whose last turn failed (the page
 * their own chat reads), and answers them in place through the
 * shared `sendAgentChatAnswer` module — passing permission answers through the
 * same Face ID approval gate as terminal approvals.
 */

import { newActionId } from "./actionId";
import { AGENT_CHAT_PAGE, type AgentChatLastFailure, actionError, actionNotice, lastTurnFailure } from "./agentChat";
import { canAllowPermission, canRetry, type ChatRequestAnswer, sendAgentChatAnswer } from "./agentChatPending";
import type { AgentChatAnswer, AgentChatPending } from "./agentChatPendingWire";
import { allowRefusals } from "./allowRefusals";
import { sendChatAction } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { isCommandError } from "./commandError";
import type { NeedsYouCard } from "./homeProjection";
import type { ipc } from "./ipc";
import { needsYouKey, rowRequestKey } from "./workWaits";

/** Pending requests read for waiting chat-owned agents, keyed by `HomeRow.row.key`. */
type HomeChatPending = Readonly<Record<string, readonly AgentChatPending[]>>;

/** What chat-owned agents in error stopped on, keyed by `HomeRow.row.key`:
 * null for one whose timeline can't be read or says none. */
/** The outcome of reading a failed chat-owned agent's timeline: a standing
 * failure, `"running"` once a new turn is under way, or `null` when no failure
 * stands (or the read failed). */
export type HomeChatFailure = AgentChatLastFailure | "running" | null;
type HomeChatFailures = Readonly<Record<string, HomeChatFailure>>;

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
		(card.status.kind === "approval" || card.status.kind === "input" || card.status.kind === "error")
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
	/** For an agent in error; absent until its timeline was read. */
	failure?: HomeChatFailure;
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
	/** Observe the open requests, also those a lead may still answer; fetches
	 * timelines only for Chat agents that wait or are in error. */
	observe(cards: readonly NeedsYouCard[]): void;
	pending(): HomeChatPending;
	failures(): HomeChatFailures;
	answers(): HomeChatAnswers;
	answer(card: NeedsYouCard, requestId: string, value: AgentChatAnswer): Promise<boolean>;
	/** Sends the message of the failed turn once more, where its chat offers that. */
	retry(card: NeedsYouCard): Promise<boolean>;
	dispose(): void;
}

export function createHomeChatRequests(port: HomeChatRequestsPort): HomeChatRequests {
	const entries = new Map<string, Entry>();
	let answers: HomeChatAnswers = {};
	const actionId = port.actionId ?? newActionId;
	/** The failed turns' messages sent without an answer, by `needsYouKey`. */
	const unanswered = new Map<string, string>();
	let disposed = false;

	const pending = (): HomeChatPending => {
		const out: Record<string, readonly AgentChatPending[]> = {};
		for (const [key, entry] of entries) {
			if (entry.pending.length > 0) out[key] = entry.pending;
		}
		return out;
	};

	const failures = (): HomeChatFailures => {
		const out: Record<string, HomeChatFailure> = {};
		for (const [key, { card, failure }] of entries) {
			if (card.status.kind === "error" && failure !== undefined) out[key] = failure;
		}
		return out;
	};

	/** Keeps what a read said the agent in error stopped on. */
	const keepFailure = (entry: Entry, failure: HomeChatFailure | undefined): void => {
		if (JSON.stringify(entry.failure) === JSON.stringify(failure)) return;
		entry.failure = failure;
		port.changed();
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
		const failed = entry.card.status.kind === "error";
		void port.read(source.hubId, target, undefined, failed ? AGENT_CHAT_PAGE : 1, false).then(
			(result) => {
				if (disposed || entries.get(rowKey) !== entry) return;
				entry.reading = false;
				const said = result.outcome === "timeline" ? result.timeline : undefined;
				if (failed && entry.observed === asked) {
					if (said) entry.settled = asked;
					// A turn runs there again, which the next listing says. One read
					// already stays while its computer is slow to answer.
					if (said?.turn) keepFailure(entry, "running");
					else keepFailure(entry, (said ? lastTurnFailure(said, entry.card.view.turnFailure) : entry.failure) ?? null);
				}
				if (failed) {
					if (result.outcome === "refused" && !RETRYABLE_REFUSALS.has(result.code ?? "")) entry.settled = asked;
				} else if (result.outcome === "timeline" && result.timeline) {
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
				if (failed && entry.observed === asked) keepFailure(entry, entry.failure ?? null);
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
					if (existing.card.status.kind !== card.status.kind) existing.failure = undefined;
					existing.card = card;
					existing.observed = observed;
					if (!existing.reading && existing.settled !== observed) read(rowKey, existing);
				}
			}
		},

		pending,
		failures,
		answers: () => answers,

		async retry(card) {
			const { source } = card.view.row;
			const recovery = card.failure?.recoveries.find((action) => action.kind === "retry");
			if (source.kind !== "hub" || !recovery) return false;
			const key = needsYouKey(card);
			if (!canRetry(answers[key])) return false;
			const settle = (next: Omit<ChatRequestAnswer, "requestId">) => {
				answers = { ...answers, [key]: { requestId: key, ...next } };
				if (!disposed) port.changed();
			};
			// Still in error at the next listing, it stopped on something else.
			const movedOn = () => {
				const entry = entries.get(card.view.row.key);
				if (entry) entry.settled = undefined;
				if (!disposed) port.readAgain();
			};
			settle({ state: "sending" });
			const agent = {
				hubId: source.hubId,
				target: { boxId: source.session.box_id, agentId: source.session.session_id },
				terminalEpoch: source.session.terminal_epoch,
			};
			try {
				// The person may have written since, here or at the computer: that
				// message is not said again over the turn it started.
				const { timeline: now } = await port.read(agent.hubId, agent.target, undefined, AGENT_CHAT_PAGE, false);
				// Its computer can't say now, so nothing goes over what may run there.
				if (!now) {
					settle({ state: "failed", problem: actionError("send") });
					return false;
				}
				if (lastTurnFailure(now)?.sequence !== card.failure?.sequence) {
					settle({ state: "sent" });
					movedOn();
					return false;
				}
				// Without an answer it may have landed: the next try is the same action.
				const id = unanswered.get(key) ?? actionId();
				unanswered.set(key, id);
				const result = await sendChatAction(port.approvalGate, agent, { kind: "send", actionId: id, text: recovery.text });
				unanswered.delete(key);
				const done = result?.state === "done";
				const problem = result && !done ? actionNotice("send", result) : undefined;
				settle(done ? { state: "sent" } : { state: "failed", problem: problem ?? actionError("send") });
				if (done) movedOn();
				return done;
			} catch {
				settle({ state: "failed", problem: actionError("send") });
				return false;
			}
		},

		async answer(card, requestId, value) {
			const { source } = card.view.row;
			if (source.kind !== "hub" || source.session.agent_chat !== true) return false;
			const agent = {
				hubId: source.hubId,
				target: { boxId: source.session.box_id, agentId: source.session.session_id },
				terminalEpoch: source.session.terminal_epoch,
			};
			const refusals = allowRefusals({ ...agent, agentId: agent.target.agentId });
			if (
				value.kind === "permission" &&
				value.allow &&
				!(
					card.chatRequest?.kind === "permission" &&
					card.chatRequest.pending.request_id === requestId &&
					canAllowPermission(card.chatRequest.rules, refusals.of(requestId) !== undefined)
				)
			) {
				return false;
			}
			const key = needsYouKey(card);
			if (answers[key]?.state === "sending") return false;
			const settle = (next: ChatRequestAnswer | undefined) => {
				const { [key]: _old, ...others } = answers;
				answers = next ? { ...others, [key]: next } : others;
				if (!disposed) port.changed();
			};
			settle({ requestId, state: "sending" });
			const outcome = await sendAgentChatAnswer(requestId, value, {
				act: (action) => sendChatAction(port.approvalGate, agent, action),
				actionId,
			});
			if (disposed) return false;
			if (outcome.state === "cancelled") {
				settle(undefined);
				return false;
			}
			if (outcome.state === "failed") {
				if (outcome.answerOnComputer) refusals.keep(requestId, outcome.notice);
				settle({ requestId, state: "failed", problem: outcome.notice });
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
