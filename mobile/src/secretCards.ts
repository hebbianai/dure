/** Only card identity, status and localized copy cross this boundary. The
 * native sheet itself gets the authoritative preview and submits the value. */
import { formatMomentIn } from "@/lib/ui/clockMoment";
import { secretSourceText } from "@/lib/team/askCard";
import { type RecentListRow, type RecentSource, recentAgent, recentList } from "@/lib/team/recentConversations";
import type { HubSessions, UnifiedRow } from "./allSessions";
import iconKey from "./assets/icon-key.svg";
import { element } from "./dom";
import { OWN_BOX } from "./hostListing";
import { currentLanguage, t } from "./i18n";
import { invoke } from "./invokeCommand";
import { acknowledgeEnd, foreground } from "./secretEnds";
import { sheetWords } from "./secretWords";
import { isServer } from "./personalPlaces";
import { type PersonalTalk, talkAgent } from "./personalCommands";
import type { RowMenuItem } from "./sessionRowMenu";

const reasons = {
	permission_required: "talk.secret.permission",
	target_unavailable: "team.secret.elsewhereUnnamed",
	unsupported: "team.secret.elsewhereUnnamed",
	no_room: "talk.secret.full",
	invalid_input: "talk.secret.invalid",
	label_unavailable: "talk.secret.labelUnavailable",
	settled_card: "talk.secret.settled",
	unsupported_lifetime: "talk.secret.time",
};

export type SecretResult =
	| { result: "held"; deadlineMs?: number; nowMs?: number; repeated?: boolean; label: string; source: { kind: "computer" } | { kind: "phone"; name: string } }
	| { result: "stopped"; agent: string; label: string }
	| { result: "expired" }
	| { result: "accepted"; seq: number }
	| { result: "taken_back" | "unknown" | "cancelled" }
	| { result: "refused"; reason: keyof typeof reasons };

export interface SecretPort {
	available(): boolean;
	leave?(): void;
	told?(seq: number): void;
	inspect(seq: number): Promise<SecretResult>;
	give(seq?: number): Promise<SecretResult>;
	takeBack(seq: number): Promise<SecretResult>;
}

export function secretPort(talk: PersonalTalk, hubs: () => readonly HubSessions[]): SecretPort | undefined {
	const { source, row } = talk;
	const party = talkAgent(row);
	const agentId = party?.agentId;
	if (!agentId || party.here === false || row.kind !== "dm" || isServer(source.id)) return undefined;
	const id = source.id;
	const conversation = row.conversation;
	const served = () => hubs().find((hub) => hub.hubId === id && hub.reachable && hub.secretV1);
	const available = () => !!served();
	const lifetime = () => served()?.secretUntilV1 ? { until: true } : {};
	const send = (input: object): Promise<SecretResult> =>
		available() ? invoke("hub_secret", { id, input }) : Promise.resolve({ result: "refused", reason: "unsupported" });
	return {
		available,
		told: (seq) => {
			if (served()?.secretUntilV1) void acknowledgeEnd(id, { conversation, seq });
		},
		leave: () => { void invoke("hub_secret_leave").catch(() => {}); },
		inspect: (seq) => send({ op: "inspect", conversation, agentId, seq, ...lifetime() }),
		give: (seq) => send({ op: "give", conversation, agentId, seq, ...lifetime(), words: sheetWords(t, currentLanguage()) }),
		takeBack: (seq) => send({ op: "take_back", conversation, seq }),
	};
}

/** The existing long-press menu of a Work conversation. Resolve by the
 * computer and stable agent ID together, never by the name on a row. */
export function secretMenu(
	row: UnifiedRow,
	list: { hubs: readonly HubSessions[]; said: readonly RecentSource[] },
	open: (talk: RecentListRow) => void,
): RowMenuItem[] {
	const { source } = row;
	if (source.kind !== "hub" || !source.reachable || source.session.box_id !== OWN_BOX) return [];
	const id = source.session.presentation?.agentId ?? (source.session.agent_chat ? source.session.session_id : undefined);
	const talks = recentList(list.said).filter((talk) => talk.source.id === source.hubId && recentAgent(talk.row)?.agentId === id);
	const talk = talks[0];
	if (!id || !talk || talks.length !== 1 || !secretPort(talk, () => list.hubs)?.available()) return [];
	return [{ id: "give", label: t("talk.secret.title"), icon: iconKey, run: () => open(talk) }];
}

interface Card {
	root: HTMLElement;
	open: boolean;
	sent: boolean;
	settled?: "takenBack" | "gone" | "expired" | "stopped";
	stopped?: HTMLElement;
	stopWatching?: () => void;
	expiry?: number;
	details?: { label: string; source: string; deadlineMs?: number; repeated?: boolean };
	problem?: string;
}

function deadlineLine(at: number, sent: boolean, repeated?: boolean) {
	const words = sent ? repeated ? "team.secret.waitingUntil" : "team.secret.waitingOnce" : "team.secret.held";
	const [before, after] = t(words).split("{time}");
	const line = element("p", "talk-question__note", before);
	const time = element("time", undefined, formatMomentIn(currentLanguage(), "secretUntil", { dateStyle: "medium", timeStyle: "short" }, at));
	time.dateTime = new Date(at).toISOString();
	time.style.whiteSpace = "nowrap";
	line.append(time, after ?? "");
	return line;
}

/** Status belongs only to this open screen. No question or composer draft. */
export function createSecretCards(port: SecretPort, computer: string, refresh: (seq?: number) => Promise<void>, changed: () => void) {
	const note = element("p", "talk-question__note talk-secret-status");
	note.setAttribute("role", "status");
	note.hidden = true;
	const cards = new Map<number, Card>();
	// An accepted send-first can precede its timeline row. The same card
	// moves into the conversation when that row arrives.
	const receipts = element("div", "talk-secret-receipts");
	let active: Promise<void> | undefined;
	let disposed = false;
	let previewing = false;
	let revision = 0;

	function cardFor(seq: number, open: boolean, sent = false): Card {
		let card = cards.get(seq);
		if (!card) {
			card = { root: element("div", "talk-question"), open, sent };
			cards.set(seq, card);
		} else if (!open) {
			// A stale page cannot reopen an answered card.
			card.open = false;
		}
		return card;
	}

	function refusal(reason: keyof typeof reasons) {
		const key = reasons[reason];
		return key === "team.secret.elsewhereUnnamed" && computer.trim() ? t("team.secret.elsewhere", { computer }) : t(key);
	}

	function report(line?: string) {
		note.textContent = line ?? "";
		note.hidden = !line;
	}

	async function change(seq?: number, take = false) {
		report();
		let answer: SecretResult;
		try {
			answer = await (take && seq !== undefined ? port.takeBack(seq) : port.give(seq));
		} catch {
			answer = { result: "unknown" };
		}
		if (disposed || answer.result === "cancelled") return;
		if (answer.result === "unknown") report(t(take ? "talk.secret.takeUnknown" : "talk.secret.unknown"));
		if (answer.result === "refused") report(refusal(answer.reason));
		if (answer.result === "accepted" && Number.isSafeInteger(answer.seq) && answer.seq > 0) {
			++revision;
			const card = cardFor(answer.seq, false, seq === undefined);
			seq = answer.seq;
			if (!card.root.isConnected) receipts.append(card.root);
			draw();
		} else if (seq !== undefined && (answer.result === "taken_back" ||
			(answer.result === "refused" && answer.reason === "settled_card"))) {
			++revision;
			const card = cardFor(seq, false);
			if (take) {
				window.clearTimeout(card.expiry);
				// Only inspection distinguishes a timed card's end from ordinary settlement.
				if (answer.result === "taken_back") card.settled = "takenBack";
				else if (!card.details?.deadlineMs) card.settled = "gone";
			}
			if (!card.sent) card.details = undefined;
			card.problem = undefined;
			draw();
		}
		await refresh(seq);
	}

	function act(seq?: number, take = false) {
		if (active || disposed || !port.available()) return;
		previewing = !take;
		active = change(seq, take).finally(() => {
			previewing = false;
			active = undefined;
			draw();
		});
		draw();
	}

	function draw() {
		if (disposed) return;
		for (const [seq, card] of cards) {
			const { root, open, details, settled } = card;
			const held = details && !settled && !card.problem;
			const parts = [];
			if (card.problem) parts.push(element("p", "talk-question__note", card.problem));
			if (details) {
				parts.push(element("p", "talk-question__value", details.label),
					element("p", "talk-question__note", details.source));
			} else if (card.sent) {
				parts.push(element("p", "talk-question__value", t("talk.secret.value")));
			}
			if (held && details?.deadlineMs) parts.push(deadlineLine(details.deadlineMs, card.sent, details.repeated));
			if (settled) parts.push(card.stopped ?? element("p", "talk-question__note",
				t(settled === "expired" ? "team.secret.expired" : settled === "takenBack" ? "team.secret.takenBack" : "team.secret.gone")));
			if (open || held) {
				const button = element("button", "agent-chat__option talk-question__option",
					t(held ? "team.secret.takeBack" : "talk.secret.review"));
				button.type = "button";
				button.disabled = !!active || !port.available();
				button.addEventListener("click", () => act(seq, !!held));
				parts.push(button);
			}
			root.replaceChildren(...parts);
		}
		changed();
	}

	function leave() {
		if (previewing) port.leave?.();
		previewing = false;
		++revision;
		for (const card of cards.values()) {
			window.clearTimeout(card.expiry);
			card.stopWatching?.();
			card.stopWatching = undefined;
		}
	}

	return {
		note,
		receipts,
		leave,
		pending: () => active,
		giveFirst: () => act(),
		available: port.available,
		card(seq: number, open: boolean, sent: boolean) {
			const card = cardFor(seq, open, sent);
			draw();
			return card.root;
		},
		async read(only?: number) {
			const current = ++revision;
			// A limited number of phone connections can be held at once.
			for (const [seq, card] of cards) {
				if (disposed || revision !== current || !port.available()) return;
				if ((only !== undefined && only !== seq) || card.open || !card.root.isConnected) continue;
				if (card.settled) {
					if (card.stopped && !card.stopWatching) card.stopWatching = foreground(card.stopped, () => port.told?.(seq));
					continue;
				}
				const answer = await port.inspect(seq).catch(() => undefined);
				if (disposed || revision !== current || cards.get(seq) !== card) return;
				window.clearTimeout(card.expiry);
				card.stopWatching?.();
				if (answer?.result === "held") {
					const { source, label, repeated, deadlineMs, nowMs } = answer;
					if (deadlineMs && nowMs) card.expiry = window.setTimeout(() => void refresh(seq), Math.max(1, deadlineMs - nowMs));
					card.details = { label, deadlineMs, repeated, source: secretSourceText(source.kind === "phone" ? source.name : undefined, t) };
				} else if (!card.sent) {
					card.details = undefined;
				}
				if (answer?.result === "stopped") {
					card.settled = "stopped";
					card.stopped = element("p", "talk-question__note", t("team.secret.stopped", { agent: answer.agent, label: answer.label }));
					card.stopWatching = foreground(card.stopped, () => port.told?.(seq));
				}
				if (answer?.result === "expired") card.settled = "expired";
				if (answer?.result === "refused" && answer.reason === "settled_card") card.settled = "gone";
				card.problem = answer?.result === "held" || card.settled ? undefined
					: answer?.result === "refused" ? refusal(answer.reason) : t("talk.unreachable", { computer });
				draw();
			}
		},
		dispose() {
			leave();
			disposed = true;
			cards.clear();
		},
	};
}
