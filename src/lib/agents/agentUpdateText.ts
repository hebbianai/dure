import {
	type AgentUpdateCounts,
	type AgentUpdateRowState,
	type AgentUpdateStopCause,
	type AgentUpdateWaitReason,
	agentUpdateCounts,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateRunState } from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";

const WAIT_TEXT: Record<AgentUpdateWaitReason, string> = {
	agent_working: "agents.update.state.working",
	agent_background_work: "agents.update.state.backgroundWork",
	agent_attention_required: "agents.update.state.attention",
	controller_input_pending: "agents.update.state.unsentText",
	agent_starting: "agents.update.state.starting",
	agent_state_unavailable: "agents.update.state.starting",
	agent_provider_limit: "agents.update.state.usageLimit",
	scheduled_beside_unknown: "agents.update.state.unknownWork",
	scheduled_tasks: "agents.update.state.scheduledTasks",
	account_switch_pending: "agents.update.state.accountSwitch",
	chat_move_pending: "agents.update.state.chatMove",
};

/** A backend's message as a sentence inside one of ours. */
const sentence = (message: string) =>
	/[.!?。！？]$/u.test(message) ? message : `${message}.`;

/** Why a stopped agent isn't running, in the words its pane uses. */
function stoppedText(cause: AgentUpdateStopCause, to: string): string {
	if (cause === "cannot_restart") return t("agents.update.cannotRestart");
	const stopped = t("agents.update.state.startFailed", { version: to });
	if (cause === "sign_in")
		return `${stopped} ${t("agents.chat.runtimeRepair.signInCause")}`;
	if (cause === "start")
		return `${stopped} ${t("agents.chat.runtimeRepair.startCause")}`;
	return stopped;
}

/** A row's state, in full: states wrap and are never cut. */
export function agentUpdateRowText(
	state: AgentUpdateRowState,
	versions: { from: string; to: string },
): string {
	switch (state.kind) {
		case "ready":
			return t(
				state.scheduled
					? "agents.update.state.readyScheduled"
					: "agents.update.state.ready",
			);
		case "updating":
			return t("agents.update.state.updating");
		case "updated":
			return t("agents.update.state.updated");
		case "waiting":
			return state.reason ? t(WAIT_TEXT[state.reason]) : state.message;
		case "refused":
			return state.message
				? t("agents.update.state.refused", {
						message: sentence(state.message),
						version: versions.from,
					})
				: t("agents.update.state.notUpdated", { version: versions.from });
		case "start_failed":
			return stoppedText(state.cause, versions.to);
		case "checking":
			return t("agents.update.state.checking");
	}
}

/** What an agent's pane says of its row in the Update agents run, in the
 * list's words. One that waits for its current work to end also names
 * Refresh, which restarts it now and stops that work; Refresh is no way past
 * the other reasons. While the run stops at another agent, `stoppedAt`, it
 * asks nothing, and says so. */
export function agentUpdatePaneText(
	state: AgentUpdateRowState,
	versions: { from: string; to: string },
	stoppedAt?: string,
): string {
	if (stoppedAt !== undefined) {
		return t("agents.update.stoppedLine", { name: stoppedAt });
	}
	const text = agentUpdateRowText(state, versions);
	return state.kind === "waiting" &&
		(state.reason === "agent_working" ||
			state.reason === "agent_background_work")
		? `${sentence(text)} ${t("agents.update.refreshNow")}`
		: text;
}

/** How far a run is: "2 of 5 updated. 3 wait until they rest." */
export function agentUpdateProgressText({
	total,
	updated,
	waiting,
}: AgentUpdateCounts): string {
	if (waiting === 0) {
		return t("agents.update.settings.progressNone", { updated, total });
	}
	return waiting === 1
		? t("agents.update.settings.progressOne", { updated, total })
		: t("agents.update.settings.progressMany", { updated, total, waiting });
}

/** The line under the list's title, where things stand: what an update
 * does before a run; how far it is; where it stopped; or that it's done.
 * `olderCount` is how many agents run an older Dure now. */
export function agentUpdateStatusText(
	run: Pick<AgentUpdateRunState, "rows" | "stoppedAt">,
	running: boolean,
	olderCount: number,
	version: string,
): string {
	const stopped = run.rows.find((row) => row.agentId === run.stoppedAt);
	if (stopped?.state.kind === "start_failed") {
		return t("agents.update.stoppedLine", { name: stopped.name });
	}
	const counts = agentUpdateCounts(run.rows.map((row) => row.state));
	if (running) return agentUpdateProgressText(counts);
	if (olderCount > 0) return t("agents.update.line", { version });
	return counts.updated < counts.total
		? agentUpdateProgressText(counts)
		: t("agents.update.doneLine", { version });
}
