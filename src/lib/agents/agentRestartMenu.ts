import {
	type AgentDisplayState,
	hostTurnRuns,
} from "@/lib/agents/agentStateModel";
import {
	isPending,
	restingState,
	waitsForBackgroundWorkOrAsked,
} from "@/lib/agents/agentUpdate";
import type { AgentUpdateRow } from "@/lib/agents/agentUpdateRun";
import { sentences, t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";

interface RestartMenu {
	state?: AgentDisplayState;
	runtime?: HmuxAgentRuntimeState;
	held?: Pick<AgentUpdateRow, "restart" | "state">;
	run?: boolean;
	immediate?: "refresh" | "rehost";
	version?: string;
	busy?: boolean;
	missingId?: boolean;
	finish?: { action?: string; busy: boolean };
	terminal?: boolean;
}

interface RestartEntry {
	way: "refresh" | "rehost" | "run" | "update" | "cancel" | "finish";
	label: string;
	detail?: string;
	/** The person explicitly chose to interrupt work. */
	override?: true;
	disabled?: boolean;
}

/** A refusal can supply a reason the window didn't see. A newer turn can
 * also have begun since the refusal. Name the first thing the press costs. */
function interruption({ runtime, state, held }: RestartMenu) {
	const resting = restingState(runtime);
	const reason = held?.state.kind === "waiting" ? held.state.reason : undefined;
	const question =
		resting.kind === "waiting" && resting.reason === "agent_attention_required";
	const background = runtime?.backgroundWork && !runtime.scheduledOnly;
	const draft = runtime?.heldPrompts && !runtime.heldPrompts.openedByEnter;
	if (
		reason === "agent_working" ||
		reason === "agent_starting" ||
		reason === "agent_state_unavailable" ||
		runtime?.lifecycle === "starting" ||
		(runtime && hostTurnRuns(runtime)) ||
		(state === "working" && !runtime?.backgroundWork) ||
		runtime?.attention === "approval_required" ||
		((state === "blocked" || state === "input") && !question && !draft)
	)
		return "agents.restart.stopsTurn";
	if (
		background ||
		(held && waitsForBackgroundWorkOrAsked(held.state)) ||
		reason === "scheduled_beside_unknown" ||
		reason === "scheduled_tasks"
	)
		return "agents.restart.stopsBackground";
	if (draft || reason === "controller_input_pending")
		return "agents.restart.losesText";
	if (question || reason === "agent_attention_required")
		return "agents.restart.dropsQuestion";
	if (
		state === "connecting" ||
		state === "unknown" ||
		(!runtime && state === undefined) ||
		reason === null
	)
		return "agents.restart.stopsTurn";
	return undefined;
}

/** One group for the pane and its rows. The run alone can rule out a draft
 * that hasn't held a message yet, even at a seemingly idle prompt. */
export function agentRestartEntries(menu: RestartMenu): RestartEntry[] {
	const { immediate, held, version, finish, missingId } = menu;
	if (finish)
		return finish.action
			? [
					{
						way: "finish",
						label: finish.action,
						disabled: finish.busy || undefined,
					},
				]
			: [];
	const disabled =
		menu.busy ||
		held?.state.kind === "updating" ||
		held?.state.kind === "checking" ||
		undefined;
	if (menu.terminal)
		return immediate
			? [
					{
						way: immediate,
						label: t("agents.restart.terminal"),
						detail: t("agents.restart.stopsProgram"),
						disabled,
					},
				]
			: [];

	// A row that hasn't been asked yet, such as one behind the agent the run
	// stops at, may still hold a draft that only the backend sees.
	const reason =
		interruption(menu) ??
		(held && isPending(held.state)
			? "agents.restart.losesAnyText"
			: undefined);
	const turn = reason === "agents.restart.stopsTurn";

	const entries: RestartEntry[] = [];
	if (held) {
		if (held.restart && isPending(held.state))
			entries.push({
				way: "cancel",
				label: t("agents.restart.cancel"),
				disabled,
			});
	} else if (version) {
		entries.push({
			way: "update",
			label: t("agents.update.paneAction", { version }),
			disabled,
		});
	} else if (menu.run) {
		entries.push({
			way: "run",
			label: t(turn ? "agents.restart.afterTurn" : "agents.restart.action"),
			disabled,
		});
	}

	if (immediate && (turn || (reason && held) || (!held && !entries.length))) {
		const loss = reason && t(reason);
		const detail =
			loss && version
				? sentences([loss, t("agents.restart.startsWith", { version })])
				: loss;
		entries.push({
			way: immediate,
			override: reason ? true : undefined,
			label: t(reason ? "agents.restart.now" : "agents.restart.action"),
			detail: missingId ? t("workspace.refresh.identityUnavailable") : detail,
			disabled: disabled || missingId,
		});
	}
	return entries;
}
