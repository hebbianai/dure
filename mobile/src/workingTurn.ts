import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { WorkingTurn } from "@/lib/hub/sessionPresentation";
import { workedForIn } from "@/lib/ui/compactDuration";
import {
	type HeavyTurnWait,
	keepDurationUnitsTogether,
	sameHeavyTurnWait,
} from "@/lib/work/heavyTurnWait";
import type { TurnClock } from "./computerClock";
import { element } from "./dom";
import { currentLanguage, t } from "./i18n";

export interface LiveTurn extends WorkingTurn {
	readonly turnClock?: TurnClock;
}

/** Older computers only say that the agent works. */
export function workingTurn({
	workingSinceMs,
	compactingSinceMs,
	progressUnconfirmed,
	programReport,
	heavyTurnWait,
	turnClock,
}: LiveTurn): true | LiveTurn {
	return workingSinceMs === undefined &&
		compactingSinceMs === undefined &&
		!progressUnconfirmed &&
		!programReport &&
		heavyTurnWait === undefined
		? true
		: { workingSinceMs, compactingSinceMs, progressUnconfirmed, programReport, heavyTurnWait, turnClock };
}

export function isCompacting(turn: boolean | LiveTurn | undefined): boolean {
	return typeof turn === "object" && turn.compactingSinceMs !== undefined;
}

/** Whether both say the same, apart from the clock their time is counted by. */
export function sameTurn(a: LiveTurn, b: LiveTurn): boolean {
	return (
		a.compactingSinceMs === b.compactingSinceMs &&
		a.workingSinceMs === b.workingSinceMs &&
		a.progressUnconfirmed === b.progressUnconfirmed &&
		a.programReport === b.programReport &&
		sameHeavyTurnWait(a.heavyTurnWait, b.heavyTurnWait)
	);
}

function heavyTurnWaitBase(wait: HeavyTurnWait): string {
	return wait.ahead === 1
		? t("work.conversations.heavyTurnWaitOne")
		: t("work.conversations.heavyTurnWaitOther", { count: wait.ahead });
}

export function stateWords(state: AgentDisplayState, turn: WorkingTurn): string {
	if ((state === "working" || state === "waiting") && turn.compactingSinceMs !== undefined) return t("common.compacting");
	if (state === "working" && turn.heavyTurnWait !== undefined) {
		return heavyTurnWaitBase(turn.heavyTurnWait);
	}
	return t(state === "working" && turn.progressUnconfirmed
		? "agents.progress.unconfirmed"
		: AGENT_STATUS_MARK[state].labelKey);
}

export function compactionCaption(agent?: string): string {
	return agent ? t("talk.delivery.compacting", { agent }) : t("chat.sentWhileCompacting");
}

type Time = HTMLElement & { clock: TurnClock };

export function workingWords(turn: LiveTurn, surface: "list" | "conversation" = "conversation"): HTMLElement {
	const heavy = turn.compactingSinceMs === undefined ? turn.heavyTurnWait : undefined;
	const words = element(
		"span",
		"working-turn",
		surface === "conversation" && turn.compactingSinceMs !== undefined
			? t("common.compactingConversation")
			: stateWords("working", turn),
	);
	if (heavy?.program) {
		words.append(element("span", "working-turn__program", ` · ${heavy.program}`));
	}
	setWorkingTime(words, turn);
	return words;
}

/** The existing status line in both kinds of chat. Only a visible
 * compaction or heavy-turn wait needs a clock here. */
export function chatStatusClock(status: HTMLElement) {
	let stop: (() => void) | undefined;
	return (visible: boolean) => {
		stop?.();
		stop = visible && status.querySelector("[data-working-since]") ? followWorkingMinutes(status) : undefined;
	};
}

/** A clock can be replaced without replacing or announcing the line. */
export function setWorkingTime(words: HTMLElement, turn: LiveTurn) {
	const previous = words.querySelector<Time>("[data-working-since]");
	const isHeavy = turn.compactingSinceMs === undefined && turn.heavyTurnWait !== undefined;
	const since = turn.compactingSinceMs ?? turn.heavyTurnWait?.sinceMs ?? turn.workingSinceMs;
	if (since === undefined || !turn.turnClock) return previous?.remove();
	const time = Object.assign(previous ?? element("span"), { clock: turn.turnClock });
	time.dataset.workingSince = String(since);
	if (isHeavy) time.dataset.heavyTurnWait = "1";
	else delete time.dataset.heavyTurnWait;
	showTime(time);
	if (!previous) {
		const program = words.querySelector(".working-turn__program");
		if (program) words.insertBefore(time, program);
		else words.append(time);
	}
}

function showTime(node: Time): number {
	const now = node.clock.now();
	const since = Number(node.dataset.workingSince);
	const time = now === undefined ? "" : workedForIn(currentLanguage(), since, now);
	const suffix = !time
		? ""
		: node.dataset.heavyTurnWait === "1"
			? t("work.conversations.heavyTurnWaitElapsed", {
					time: keepDurationUnitsTogether(time),
				})
			: ` · ${time}`;
	if (node.textContent !== suffix) node.textContent = suffix;
	return now === undefined || !node.clock.running()
		? Infinity
		: 60_000 - (Math.max(0, now - since) % 60_000);
}

/** One deadline across all computers in this list. The census owns pauses
 * and resumes. A newly drawn search result just reads the frozen clock.
 * It follows the rows present when it is bound: a working row that is drawn
 * later, such as in a group on opening, needs the list bound again. */
export function followWorkingMinutes(root: HTMLElement): () => void {
	const times = [...root.querySelectorAll<Time>("[data-working-since]")];
	let timer: ReturnType<typeof setTimeout> | undefined;
	function tick() {
		clearTimeout(timer);
		let delay = Infinity;
		for (const time of times) delay = Math.min(delay, showTime(time));
		if (Number.isFinite(delay)) timer = setTimeout(tick, delay);
	}
	const clocks = new Set(times.map(time => time.clock));
	const stops = [...clocks].map(clock => clock.follow(tick));
	tick();
	return () => {
		clearTimeout(timer);
		for (const stop of stops) stop();
	};
}
