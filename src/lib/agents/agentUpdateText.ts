import {
	type AgentUpdateCandidate,
	type AgentUpdateCounts,
	type AgentUpdateRowState,
	type AgentUpdateStopCause,
	type AgentUpdateWaitReason,
	agentUpdateCounts,
	isPending,
	oneRelease,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateRunState } from "@/lib/agents/agentUpdateRun";
import { credentialAccountName } from "@/lib/agents/agentLaunchCredential";
import { parkedCheckWords } from "@/lib/agents/ownLoginCause";
import { sentences, t } from "@/lib/i18n";
import { useStore } from "@/store";
import {
	type BackgroundProcessesV1,
	processNames,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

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
	asked_to_finish: "agents.update.state.asked",
	trying_again: "agents.update.state.tryingAgain",
	account_switch_pending: "agents.update.state.accountSwitch",
	chat_move_pending: "agents.update.state.chatMove",
};

/** A row's message, which is the app's own, as a sentence inside another. */
const sentence = (message: string) =>
	/[.!?。！？]$/u.test(message) ? message : `${message}.`;

/** The failed check of a stopped agent's account, with its fix, in the words
 * its pane uses; undefined when the app doesn't word it. After the fix the
 * person tries again, or with `next` resumes the agent. */
function checkCause(
	check: string | undefined,
	account: string | null | undefined,
	next?: "resume",
): string | undefined {
	const named =
		account === undefined
			? undefined
			: credentialAccountName(account, useStore.getState().accounts);
	return (check && parkedCheckWords(check, { account: named, next })) || undefined;
}

/** Why a stopped agent isn't running. */
function stoppedText(
	cause: AgentUpdateStopCause,
	to: string,
	check?: string,
	account?: string | null,
): string {
	if (cause === "cannot_restart") return t("agents.update.cannotRestart");
	const stopped = t("agents.update.state.startFailed", { version: to });
	if (cause === "sign_in")
		return `${stopped} ${
			checkCause(check, account) ?? t("agents.chat.runtimeRepair.signInCause")
		}`;
	if (cause === "start")
		return `${stopped} ${t("agents.chat.runtimeRepair.startCause")}`;
	return stopped;
}

/** What "Restart anyway" asks: it names the processes the restart stops. With
 * none to name, a script the agent started may still run; `null` is a list
 * that couldn't be read, which it says too. It also counts the processes that
 * it doesn't stop, so that the names don't read as all there are. */
export function stopBackgroundConfirmText(
	read: BackgroundProcessesV1 | null,
): string {
	if (read?.backgroundProcesses.length) {
		const more = read.moreBackgroundProcesses;
		const stops = t("agents.update.stopProcessesConfirm", {
			processes: processNames(read.backgroundProcesses),
		});
		if (more === 0) return stops;
		return sentences([
			stops,
			more === 1
				? t("agents.update.stopProcessesMore.one")
				: t("agents.update.stopProcessesMore.other", { n: more }),
		]);
	}
	const mayRun = t("agents.update.stopBackgroundConfirm");
	return read === null
		? sentences([mayRun, t("agents.update.stopProcessesUnread")])
		: mayRun;
}

/** Whether the update worked and a process it was to stop still runs. */
export function agentUpdateLeftProcesses(state: AgentUpdateRowState): boolean {
	return state.kind === "updated" && Boolean(state.agreed?.stillRunning.length);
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
		case "updated": {
			const running = state.agreed?.stillRunning ?? [];
			const wait = state.waitingForAnswer && t("agents.update.state.attention");
			if (running.length > 0) {
				const warning = t("agents.update.state.stillRuns", {
					processes: processNames(running),
				});
				return wait ? sentences([warning, wait]) : warning;
			}
			if (wait) return wait;
			return t(
				state.untold
					? "agents.update.state.updatedUntold"
					: "agents.update.state.updated",
			);
		}
		case "waiting":
			return state.reason
				? t(WAIT_TEXT[state.reason])
				: state.message || t("agents.update.state.waitsToRestart");
		case "refused":
			return state.message
				? t("agents.update.state.refused", {
						message: sentence(state.message),
						version: versions.from,
					})
				: t("agents.update.state.notUpdated", { version: versions.from });
		case "start_failed":
			return stoppedText(state.cause, versions.to, state.check, state.account);
		case "checking":
			return t("agents.update.state.checking");
	}
}

/** The state of a restart the person asked of one agent: the same states,
 * without a word of an update. How it ended names the agent, and one that
 * stopped says the way on. `stoppedAt` names the agent the update stopped
 * at: until the person goes on there, this one waits too. */
export function agentRestartText(
	{ name, fromVersion: from, toVersion: to }: AgentUpdateCandidate,
	state: AgentUpdateRowState,
	stoppedAt?: string,
): string {
	if (stoppedAt !== undefined && isPending(state))
		return t("agents.restart.stoppedLine", { agent: name, name: stoppedAt });
	switch (state.kind) {
		case "ready":
			return t("agents.update.betweenTurns");
		case "updating":
			return t("agents.restart.restarting");
		case "updated":
			return t("agents.restart.done", { name });
		case "refused": {
			const kept = t("agents.restart.refused", { name });
			return state.message ? `${kept} ${sentence(state.message)}` : kept;
		}
		case "start_failed": {
			if (state.cause === "cannot_restart")
				return t("agents.restart.cannot", { name });
			const stopped = t("agents.restart.startFailed", { name });
			// A failed check ends with its own way on.
			const checked = checkCause(state.check, state.account, "resume");
			if (checked) return `${stopped} ${checked}`;
			const open = t("agents.restart.openToResume");
			return state.cause === "sign_in"
				? `${stopped} ${t("agents.chat.runtimeRepair.signInCause")} ${open}`
				: `${stopped} ${open}`;
		}
		default:
			return state.kind === "waiting" && state.reason === "agent_provider_limit"
				? t("agents.restart.usageLimit")
				: agentUpdateRowText(state, { from, to });
	}
}

/** What an agent's pane says of its row in the Update agents run, in the
 * list's words. One that waits for its current work to end also names
 * Refresh, which restarts it now and stops that work. The large window
 * has no Refresh action. While the run stops at another agent, `stoppedAt`, it
 * asks nothing, and says so. */
export function agentUpdatePaneText(
	state: AgentUpdateRowState,
	versions: { from: string; to: string },
	stoppedAt?: string,
	surface: "pane" | "large_window" = "pane",
): string {
	if (stoppedAt !== undefined) {
		return t("agents.update.stoppedLine", { name: stoppedAt });
	}
	const text = agentUpdateRowText(state, versions);
	return surface === "pane" &&
		state.kind === "waiting" &&
		(state.reason === "agent_working" ||
			state.reason === "agent_background_work" ||
			state.reason === "asked_to_finish")
		? `${sentence(text)} ${t("agents.update.refreshNow")}`
		: text;
}

/** The same for `candidate`, whose row may be a restart the person asked. */
export function agentPaneRowText(
	candidate: AgentUpdateCandidate,
	state: AgentUpdateRowState,
	stoppedAt?: string,
	surface: "pane" | "large_window" = "pane",
): string {
	return candidate.restart
		? agentRestartText(candidate, state, stoppedAt)
		: agentUpdatePaneText(
				state,
				{ from: candidate.fromVersion, to: candidate.toVersion },
				stoppedAt,
				surface,
			);
}

/** How far a run is: "3 of 5 updated. 1 waits until it rests. 1 waits for
 * you.", each wait only when some row has it. */
export function agentUpdateProgressText({
	total,
	updated,
	waiting,
	waitingForYou,
}: AgentUpdateCounts): string {
	return sentences([
		t("agents.update.settings.progress", { updated, total }),
		...(waiting === 0
			? []
			: [
					waiting === 1
						? t("agents.update.settings.restsOne")
						: t("agents.update.settings.restsMany", { count: waiting }),
				]),
		...(waitingForYou === 0
			? []
			: [
					waitingForYou === 1
						? t("agents.update.settings.forYouOne")
						: t("agents.update.settings.forYouMany", {
								count: waitingForYou,
							}),
				]),
	]);
}

/** The line under the list's title, where things stand: what an update
 * does before a run, while some agents run an older Dure (`older`); how far
 * it is; where it stopped; or that the agents listed are up to date. */
export function agentUpdateStatusText(
	run: Pick<AgentUpdateRunState, "rows" | "stoppedAt">,
	running: boolean,
	older: readonly Pick<AgentUpdateCandidate, "toVersion">[],
): string {
	const stopped = run.rows.find((row) => row.agentId === run.stoppedAt);
	if (stopped?.state.kind === "start_failed") {
		return t("agents.update.stoppedLine", { name: stopped.name });
	}
	const counts = agentUpdateCounts(run.rows.map((row) => row.state));
	if (running) return agentUpdateProgressText(counts);
	if (older.length > 0) {
		const version = oneRelease(older);
		return version === null
			? t("agents.update.lineReleases")
			: t("agents.update.line", { version });
	}
	if (counts.updated < counts.total) return agentUpdateProgressText(counts);
	// The list speaks only of its own agents, so it can name their release.
	const doneVersion = oneRelease(run.rows);
	return doneVersion === null
		? t("agents.update.doneLineReleases")
		: t("agents.update.doneLine", { version: doneVersion });
}
