import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { WorkingTurn } from "@/lib/hub/sessionPresentation";
import { workedForIn } from "@/lib/ui/compactDuration";
import { element } from "./dom";
import { currentLanguage, t } from "./i18n";

/** Older computers only say that the agent works. */
export function workingTurn({ workingSinceMs, progressUnconfirmed, programReport }: WorkingTurn): true | WorkingTurn {
	return workingSinceMs === undefined && !progressUnconfirmed && !programReport
		? true
		: { workingSinceMs, progressUnconfirmed, programReport };
}

export function stateWords(state: AgentDisplayState, turn: WorkingTurn): string {
	return t(state === "working" && turn.progressUnconfirmed
		? "agents.progress.unconfirmed"
		: AGENT_STATUS_MARK[state].labelKey);
}

export function workingWords(turn: WorkingTurn, now: number): HTMLElement {
	const words = element("span", "working-turn", stateWords("working", turn));
	if (turn.workingSinceMs !== undefined) {
		const time = element("span");
		time.dataset.workingSince = String(turn.workingSinceMs);
		showTime(time, turn.workingSinceMs, now);
		words.append(time);
	}
	return words;
}

function showTime(node: HTMLElement, since: number, now: number) {
	const time = workedForIn(currentLanguage(), since, now);
	const suffix = time ? ` · ${time}` : "";
	if (node.textContent !== suffix) node.textContent = suffix;
}

/** One deadline for the whole list, at the next turn's minute boundary.
 * Update only the time so scrolling, focus and the open composer stay put. */
export function followWorkingMinutes(root: HTMLElement, now = Date.now): () => void {
	let timer: ReturnType<typeof setTimeout> | undefined;
	function tick() {
		clearTimeout(timer);
		if (document.visibilityState === "hidden") return;
		const at = now();
		let delay = Infinity;
		for (const node of root.querySelectorAll<HTMLElement>("[data-working-since]")) {
			const since = Number(node.dataset.workingSince);
			showTime(node, since, at);
			delay = Math.min(delay, 60_000 - (Math.max(0, at - since) % 60_000));
		}
		if (Number.isFinite(delay)) timer = setTimeout(tick, delay);
	}
	// Search replaces its results without rebinding the list.
	const results = root.querySelector(".work-results");
	const observer = results && new MutationObserver(tick);
	if (results) observer?.observe(results, { childList: true });
	document.addEventListener("visibilitychange", tick);
	tick();
	return () => {
		clearTimeout(timer);
		observer?.disconnect();
		document.removeEventListener("visibilitychange", tick);
	};
}
