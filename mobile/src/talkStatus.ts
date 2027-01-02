/**
 * Working turn and stale-read status line for a Work conversation (`talkView.ts`).
 */

import { programReport } from "@/lib/agents/programStatus";
import type { PrincipalId, TeamConversationProgress, TeamMessage } from "@/lib/team/teamModel";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { quietProgressDetail, unansweredStretchSinceMs } from "@/lib/work/quietProgress";
import { element, loader } from "./dom";
import { currentLanguage, t } from "./i18n";
import { relativeTime } from "./relativeTime";
import {
	createWorkingStatus,
	followWorkingMinutes,
	type LiveTurn,
	turnStatus,
} from "./workingTurn";

export interface TalkStatusOptions {
	readonly status: HTMLElement;
	readonly closed?: HTMLElement;
	readonly showHint: (text: string | undefined) => void;
	readonly computer: string;
	readonly agentName: string;
	readonly terminal?: () => (() => void) | undefined;
	readonly now: () => number;
}

export interface TalkStatusState {
	readonly messages: readonly TeamMessage[] | undefined;
	readonly progress: TeamConversationProgress | undefined;
	readonly viewer: PrincipalId;
	readonly match: number | undefined;
	readonly stale: boolean;
	readonly works: boolean | LiveTurn;
	readonly readAtMs: number | undefined;
	readonly visible: boolean;
	readonly disposed: boolean;
}

export function createTalkStatus(options: TalkStatusOptions) {
	const { status, closed, showHint, computer, agentName, now } = options;
	const showTurn = createWorkingStatus(status);
	let hasTurn = false;
	let stopMinutes: (() => void) | undefined;

	function showReport(detail: string | undefined, finding: boolean): void {
		status.classList.toggle("talk__status--finding", finding);
		const previous = status.querySelector(".talk__report");
		if (!detail) {
			previous?.remove();
			return;
		}
		const text = finding ? detail : ` · ${detail}`;
		if (!previous) status.append(element("span", "talk__report", text));
		else if (previous.textContent !== text) previous.textContent = text;
	}

	return {
		hasTurn: () => hasTurn,
		paint({ messages, viewer, progress, match, stale, works, readAtMs, visible, disposed }: TalkStatusState): void {
			const turn = messages && match === undefined && !stale && typeof works === "object" ? works : undefined;
			const working = messages && match === undefined && !stale && works;
			const shown = turn && turnStatus(turn);
			const report = shown?.kind === "heavy" || shown?.kind === "quiet" ? undefined : programReport(turn?.programReport);
			const quiet = working && progress && (!shown || shown.kind === "working")
				? quietProgressDetail({
					now: { kind: "responding", display: "working", reported: report },
					sideOpen: false,
					stretchSinceMs: unansweredStretchSinceMs(messages, viewer),
					nowMs: turn?.turnClock?.now() ?? now(),
					progress,
				}) : undefined;
			if (turn && shown) {
				showTurn(shown, turn.turnClock, shown.kind === "quiet" && !!options.terminal?.());
			} else {
				const parts: Node[] = [];
				if (!messages) {
					if (!stale) parts.push(loader(12));
					const said = stale ? t("talk.unreachable", { computer }) : t("chat.loading");
					parts.push(element("span", undefined, said));
				} else if (match !== undefined) {
					if (!messages.some(({ seq }) => seq === match)) parts.push(element("span", undefined, t("talk.match.missing")));
				} else if (works === true && !stale) {
					parts.push(loader(12), element("span", undefined, t(quiet ? "common.working" : "chat.status.working")));
				}
				status.replaceChildren(...parts);
			}
			if (quiet?.kind === "activity") {
				const age = quiet.nowMs - quiet.atMs < 60_000 ? t("방금") : relativeTime(quiet.atMs, quiet.nowMs);
				showReport(t("chat.backgroundWork.activeAgo", { age }), false);
			} else if (quiet?.kind === "finding") {
				showReport(quiet.text, true);
			} else {
				showReport(report ? t("agents.row.programQuote", { message: report }) : undefined, false);
			}
			hasTurn = turn !== undefined;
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
