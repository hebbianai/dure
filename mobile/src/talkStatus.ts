/**
 * Working turn and stale-read status line for a Work conversation (`talkView.ts`).
 */

import { programReport } from "@/lib/agents/programStatus";
import type { TeamConversationProgress, TeamMessage } from "@/lib/team/teamModel";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { sameHeavyTurnWait } from "@/lib/work/heavyTurnWait";
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";
import { relativeTime } from "./relativeTime";
import {
	followWorkingMinutes,
	type LiveTurn,
	setWorkingTime,
	stateWords,
	workingWords,
} from "./workingTurn";

export interface TalkStatusOptions {
	readonly status: HTMLElement;
	readonly closed?: HTMLElement;
	readonly showHint: (text: string | undefined) => void;
	readonly computer: string;
	readonly agentName: string;
	readonly now: () => number;
}

export interface TalkStatusState {
	readonly messages: readonly TeamMessage[] | undefined;
	readonly progress?: TeamConversationProgress;
	readonly match: number | undefined;
	readonly stale: boolean;
	readonly works: boolean | LiveTurn;
	readonly readAtMs: number | undefined;
	readonly visible: boolean;
	readonly disposed: boolean;
}

export function createTalkStatus(options: TalkStatusOptions) {
	const { status, closed, showHint, computer, agentName, now } = options;
	let drawnTurn: LiveTurn | undefined;
	let stopMinutes: (() => void) | undefined;

	function showReport(detail: string | undefined): void {
		const previous = status.querySelector(".talk__report");
		if (!detail) {
			previous?.remove();
			return;
		}
		const text = ` · ${detail}`;
		if (!previous) status.append(element("span", "talk__report", text));
		else if (previous.textContent !== text) previous.textContent = text;
	}

	return {
		hasTurn: () => drawnTurn !== undefined,
		paint({ messages, progress, match, stale, works, readAtMs, visible, disposed }: TalkStatusState): void {
			const turn = messages && match === undefined && !stale && typeof works === "object" ? works : undefined;
			if (turn) {
				// The status is a live region. Leave its loader and unchanged words
				// mounted when a different row or just the program's report changed.
				const words = status.querySelector<HTMLElement>(".working-turn");
				const heavyChanged = !sameHeavyTurnWait(drawnTurn?.heavyTurnWait, turn.heavyTurnWait);
				const quietWait = turn.compactingSinceMs === undefined && turn.heavyTurnWait !== undefined;
				if (!drawnTurn || !words || drawnTurn.compactingSinceMs !== turn.compactingSinceMs || heavyChanged) {
					status.replaceChildren(...(turn.progressUnconfirmed || quietWait ? [] : [loader(12)]), workingWords(turn));
				} else {
					if (drawnTurn.progressUnconfirmed !== turn.progressUnconfirmed) {
						if (turn.progressUnconfirmed || quietWait) status.querySelector(".dure-loader")?.remove();
						else status.prepend(loader(12));
						if (words.firstChild && turn.compactingSinceMs === undefined && !quietWait)
							words.firstChild.nodeValue = stateWords("working", turn);
					}
					if (drawnTurn.workingSinceMs !== turn.workingSinceMs || drawnTurn.turnClock !== turn.turnClock)
						setWorkingTime(words, turn);
				}
			} else {
				const parts: Node[] = [];
				if (!messages) {
					if (!stale) parts.push(loader(12));
					const said = stale ? t("talk.unreachable", { computer }) : t("chat.loading");
					parts.push(element("span", undefined, said));
				} else if (match !== undefined) {
					if (!messages.some(({ seq }) => seq === match)) parts.push(element("span", undefined, t("talk.match.missing")));
				} else if (works === true && !stale) {
					parts.push(loader(12), element("span", undefined, t("chat.status.working")));
				}
				status.replaceChildren(...parts);
			}
			if (messages && match === undefined && !stale && works) {
				const quiet = turn?.progressUnconfirmed || turn?.compactingSinceMs !== undefined || turn?.heavyTurnWait
					? undefined : progress;
				const message = programReport(quiet?.summary ?? (turn?.heavyTurnWait ? undefined : turn?.programReport));
				const at = quiet?.activityAtMs;
				const clock = turn?.turnClock?.now() ?? now();
				showReport(message ? t("agents.row.programQuote", { message })
					: at && at <= clock ? t("chat.backgroundWork.activeAgo", { age: relativeTime(at, clock) }) : undefined);
			}
			drawnTurn = turn;
			stopMinutes?.();
			stopMinutes = visible && !disposed && turn?.turnClock ? followWorkingMinutes(status) : undefined;
			status.hidden = status.childElementCount === 0;
			const old = stale && readAtMs !== undefined ? staleText(computer, readAtMs, now()) : undefined;
			if (closed) {
				const said = [t("talk.gone", { agent: agentName }), ...(old ? [old] : [])];
				closed.replaceChildren(...said.map((line) => element("p", undefined, line)));
			} else showHint(old);
		},
		dispose(): void {
			stopMinutes?.();
			stopMinutes = undefined;
		},
	};
}

/** Why these words may be old: their computer can't be reached, and since when. */
function staleText(computer: string, readAtMs: number, nowMs: number): string {
	return t("talk.stale", { computer, time: momentLabelIn(currentLanguage(), readAtMs, nowMs) });
}
