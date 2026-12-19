import type {
	AgentUpdateCounts,
	AgentUpdateRowState,
	AgentUpdateWaitReason,
} from "@/lib/agents/agentUpdate";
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
};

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
			return t("agents.update.state.refused", {
				message: state.message,
				version: versions.from,
			});
		case "start_failed":
			return t("agents.update.state.startFailed", {
				message: state.message,
				version: versions.to,
			});
	}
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
