// What a person reads when a backend leaves agents where they were after a
// move (agentManagerChoiceState.ts): one sentence that says so, then why, in
// the app's language. A refusal code the backend names maps to its own
// sentence and any other to a general one, so no code is ever shown. A
// backend that predates manager links offers the update check, which is the
// fix.
import type { AgentManagerMoveFailure } from "@/lib/agents/agentManagerChoiceState";
import { t } from "@/lib/i18n";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { showErrorToast } from "@/lib/toast";

/** Each refusal `agent_manager.choose` names, as the reason a person reads. */
const REFUSAL_REASONS: Readonly<Record<string, string>> = {
	agent_manager_no_run_parent: "agents.manager.refusal.noRunParent",
	agent_manager_client_link: "agents.manager.refusal.clientLink",
	agent_manager_agent_not_found: "agents.manager.refusal.agentNotFound",
	agent_manager_manager_not_found: "agents.manager.refusal.managerNotFound",
	agent_manager_manager_is_moving: "agents.manager.refusal.managerIsMoving",
	agent_manager_manager_below: "agents.manager.refusal.managerBelow",
	agent_manager_chain_too_long: "agents.manager.refusal.chainTooLong",
};

/** The sentence for agents a move left where they were. */
function agentManagerMoveFailureText(failure: AgentManagerMoveFailure): string {
	const reason = t(
		failure.reason === "backend_outdated"
			? "agents.manager.backendOutdated"
			: (REFUSAL_REASONS[failure.code] ?? "agents.manager.refusal.other"),
	);
	return failure.agentIds.length === 1
		? t("agents.manager.moveFailed", { reason })
		: t("agents.manager.moveManyFailed", {
				n: failure.agentIds.length,
				reason,
			});
}

/** Shows each failure as an error toast; an older backend's offers the
 * update check. */
export function reportAgentManagerMoveFailures(
	failures: readonly AgentManagerMoveFailure[],
): void {
	for (const failure of failures) {
		showErrorToast(
			agentManagerMoveFailureText(failure),
			failure.reason === "backend_outdated"
				? {
						action: {
							label: t("settings.general.appUpdates.check"),
							run: checkForAppUpdatesInSettings,
						},
					}
				: undefined,
		);
	}
}
