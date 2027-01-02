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
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";

export interface LiveTurn extends WorkingTurn {
	readonly turnClock?: TurnClock;
}

/** Older computers only say that the agent works. */
export function workingTurn({
	workingSinceMs,
	compactingSinceMs,
	quietSinceMs,
	progressUnconfirmed,
	programReport,
	heavyTurnWait,
	turnClock,
}: LiveTurn): true | LiveTurn {
	return workingSinceMs === undefined &&
		compactingSinceMs === undefined &&
		quietSinceMs === undefined &&
		!progressUnconfirmed &&
		!programReport &&
		heavyTurnWait === undefined
		? true
		: { workingSinceMs, compactingSinceMs, quietSinceMs, progressUnconfirmed, programReport, heavyTurnWait, turnClock };
}

export function isCompacting(turn: boolean | LiveTurn | undefined): boolean {
	return typeof turn === "object" && turn.compactingSinceMs !== undefined;
}

/** Whether both say the same, apart from the clock their time is counted by. */
export function sameTurn(a: LiveTurn, b: LiveTurn): boolean {
	return (
		a.compactingSinceMs === b.compactingSinceMs &&
		a.workingSinceMs === b.workingSinceMs &&
		a.quietSinceMs === b.quietSinceMs &&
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

/** Pick the words and their clock together, for both the list and the open conversation. */
export function turnStatus(turn: WorkingTurn) {
	if (turn.compactingSinceMs !== undefined) return { kind: "compacting", sinceMs: turn.compactingSinceMs } as const;
	if (turn.heavyTurnWait) return { kind: "heavy", sinceMs: turn.heavyTurnWait.sinceMs, wait: turn.heavyTurnWait } as const;
	if (turn.quietSinceMs !== undefined) return { kind: "quiet", sinceMs: turn.quietSinceMs } as const;
	return { kind: turn.progressUnconfirmed ? "unconfirmed" : "working", sinceMs: turn.workingSinceMs } as const;
}

type TurnStatus = ReturnType<typeof turnStatus>;

function label(shown: TurnStatus, conversation: boolean): string {
	switch (shown.kind) {
		case "compacting": return t(conversation ? "common.compactingConversation" : "common.compacting");
		case "heavy": return heavyTurnWaitBase(shown.wait);
		case "quiet": return t("agents.progress.noOutput");
		case "unconfirmed": return t("agents.progress.unconfirmed");
		case "working": return t(AGENT_STATUS_MARK.working.labelKey);
	}
}

export function stateWords(state: AgentDisplayState, turn: WorkingTurn): string {
	if (state === "working" || (state === "waiting" && isCompacting(turn))) return label(turnStatus(turn), false);
	return t(AGENT_STATUS_MARK[state].labelKey);
}

export function compactionCaption(agent?: string): string {
	return agent ? t("talk.delivery.compacting", { agent }) : t("chat.sentWhileCompacting");
}

type Time = HTMLElement & { clock: TurnClock };

export function workingWords(turn: LiveTurn, surface: "list" | "conversation" = "conversation"): HTMLElement {
	return turnLine(turnStatus(turn), turn.turnClock, surface);
}

function turnLine(shown: TurnStatus, clock: TurnClock | undefined, surface: "list" | "conversation"): HTMLElement {
	const words = element("span", "working-turn", label(shown, surface === "conversation"));
	if (shown.kind === "quiet") words.classList.add("working-turn--quiet");
	if (shown.kind === "heavy" && shown.wait.program) {
		words.append(element("span", "working-turn__program", ` · ${shown.wait.program}`));
	}
	setWorkingTime(words, shown, clock);
	return words;
}

/** Keep the live region's words in place across listing and timeline reads. */
export function createWorkingStatus(status: HTMLElement) {
	status.setAttribute("role", "status");
	let previous: TurnStatus | undefined;
	return (shown: TurnStatus, clock?: TurnClock, terminal = false) => {
		const words = status.querySelector<HTMLElement>(".working-turn");
		const explanation = shown.kind === "quiet" ? t("agents.progress.noOutputDescription", {
			check: t(terminal ? "agents.progress.checkTerminal" : "terminal.recovery.checkOnComputer"),
		}) : undefined;
		if (!words || previous?.kind !== shown.kind ||
			(shown.kind === "heavy" && !sameHeavyTurnWait(previous.wait, shown.wait))) {
			const parts = [turnLine(shown, clock, "conversation")];
			if (shown.kind === "working" || shown.kind === "compacting") parts.unshift(loader(12));
			if (explanation) parts.push(element("span", "working-turn__description", explanation));
			if (words) {
				status.querySelector(".dure-loader")?.remove();
				status.querySelector(".working-turn__description")?.remove();
				words.replaceWith(...parts);
			} else status.replaceChildren(...parts);
		} else {
			setWorkingTime(words, shown, clock);
			const why = status.querySelector(".working-turn__description");
			if (why && explanation && why.textContent !== explanation) why.textContent = explanation;
		}
		previous = shown;
	};
}

/** Only a visible status with a dated turn needs a clock here. */
export function chatStatusClock(status: HTMLElement) {
	let stop: (() => void) | undefined;
	return (visible: boolean) => {
		stop?.();
		stop = visible && status.querySelector("[data-working-since]") ? followWorkingMinutes(status) : undefined;
	};
}

/** A clock can be replaced without replacing or announcing the line. */
function setWorkingTime(words: HTMLElement, shown: TurnStatus, clock?: TurnClock) {
	const previous = words.querySelector<Time>("[data-working-since]");
	if (shown.sinceMs === undefined || !clock) return previous?.remove();
	const time = Object.assign(previous ?? element("span"), { clock });
	if (!previous) time.setAttribute("aria-live", "off");
	if (time.dataset.workingSince !== String(shown.sinceMs)) time.dataset.workingSince = String(shown.sinceMs);
	if (!previous && shown.kind === "heavy") time.dataset.heavyTurnWait = "1";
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
