// Work reports top-level placements and explains backend refusals.
import { agentTitle } from "@/lib/agents/agentTitle";
import type { RetainedNoticeParent } from "@/lib/ipc/dureAgentManager";
import { t } from "@/lib/i18n";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { showErrorToast, showToast } from "@/lib/toast";
import { useStore } from "@/store";

/** Agents a backend left where they were: it predates manager links, or it
 * refused the move with `code`. */
export type AgentManagerMoveFailure = {
	readonly agentIds: readonly string[];
} & (
	| { readonly reason: "backend_outdated" }
	| { readonly reason: "refused"; readonly code: string }
);

/** Only the confirmed move knows which parent will still hear from a worker.
 * A later choice may already have replaced the optimistic placement. */
export function reportTopLevelMoves(
	moved: ReadonlySet<string>,
	retained: ReadonlyMap<string, RetainedNoticeParent>,
): void {
	const state = useStore.getState();
	const agents = new Map(state.agents.map((agent) => [agent.id, agent]));
	const lines: string[] = [];
	for (const id of moved) {
		const worker = agents.get(id);
		if (!worker?.managerChoice || !("topLevel" in worker.managerChoice)) continue;
		const name = agentTitle(worker, state);
		const parent = retained.get(id);
		if (!parent) {
			lines.push(t("agents.manager.atTopLevel", { worker: name }));
			continue;
		}
		const listed = agents.get(parent.agentId);
		const agent = parent.name ?? (listed ? agentTitle(listed, state) : parent.agentId);
		lines.push(t("agents.manager.atTopLevelWithParent", { worker: name, agent }));
	}
	if (lines.length) showToast(lines.join("\n"), { ms: 6000 });
}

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
