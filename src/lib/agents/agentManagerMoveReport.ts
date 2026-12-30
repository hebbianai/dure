// Work explains who hears from a worker after a move and why a move failed.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { sameAgentManagerChoice } from "@/lib/agents/relations/agentManagerLink";
import { agentTitle } from "@/lib/agents/agentTitle";
import type { MoveNotice } from "@/lib/ipc/dureAgentManager";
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
	| {
			readonly reason: "refused";
			readonly code: string;
			readonly details?: Record<string, unknown>;
	  }
);

/** Only the confirmed move knows which parent will still hear from a worker.
 * A later choice may already have replaced the optimistic placement. */
export function reportManagerMoves(
	moved: ReadonlySet<string>,
	retained: ReadonlyMap<string, MoveNotice>,
	choice: AgentManagerChoiceV1,
): void {
	const state = useStore.getState();
	const agents = new Map(state.agents.map((agent) => [agent.id, agent]));
	const lines: string[] = [];
	for (const id of moved) {
		const worker = agents.get(id);
		if (!worker || !sameAgentManagerChoice(worker.managerChoice, choice))
			continue;
		const name = agentTitle(worker, state);
		const notice = retained.get(id);
		if (notice === "update" && !("topLevel" in choice)) {
			const profile = agentBackendProfileId(worker);
			const hostId = worker.runtimeBinding?.source === "ssh"
				? worker.runtimeBinding.hostId
				: state.projects.find((project) => project.id === worker.projectId)?.sshHostId ?? profile;
			const host = profile === "local"
				? t("common.backend.thisComputer").toLowerCase()
				: state.sshHosts.find((entry) => entry.id === hostId)?.name || profile;
			lines.push(t("agents.manager.update", { worker: name, host }));
			continue;
		}
		const parent = typeof notice === "object" ? notice : undefined;
		const reason = typeof notice === "string" ? notice : parent?.reason;
		if (reason === "unsent" || (reason === "unchanged" && worker.leadNotTold)) {
			lines.push(t("agents.manager.unsent", { worker: name }));
			continue;
		}
		if (notice === "unchanged") {
			lines.push(t("agents.manager.resultsStay", { worker: name }));
			continue;
		}
		const started = worker.runParent && ("agentId" in worker.runParent
			? worker.runParent.agentId : worker.runParent.leadAgentId);
		const agentId = parent?.agentId ?? ("agentId" in choice ? choice.agentId : started);
		const listed = agentId && agents.get(agentId);
		const agent = parent?.name ?? (listed ? agentTitle(listed, state) : undefined);
		if (reason === "unchanged") {
			lines.push(agent && agent !== agentId
				? t("agents.manager.unchangedWithParent", { worker: name, agent })
				: t("agents.manager.unchanged", { worker: name }));
		} else if (reason === "quiet") {
			lines.push(t("agents.manager.quiet", { worker: name, agent: agent ?? agentId ?? t("common.unknown") }));
		} else if ("topLevel" in choice) {
			lines.push(parent
				? t("agents.manager.atTopLevelWithParent", { worker: name, agent: agent ?? parent.agentId })
				: t("agents.manager.atTopLevel", { worker: name }));
		}
	}
	if (lines.length) showToast(lines.join("\n"), { ms: 6000 });
}

/** Each refusal `agent_manager.choose` names, as the reason a person reads. */
const REFUSAL_REASONS: Readonly<Record<string, string>> = {
	agent_manager_agent_not_found: "agents.manager.refusal.agentNotFound",
	agent_manager_manager_not_found: "agents.manager.refusal.managerNotFound",
	agent_manager_manager_is_moving: "agents.manager.refusal.managerIsMoving",
	agent_manager_manager_below: "agents.manager.refusal.managerBelow",
	agent_manager_chain_too_long: "agents.manager.refusal.chainTooLong",
};

/** The sentence for agents a move left where they were. */
function agentManagerMoveFailureText(failure: AgentManagerMoveFailure): string {
	const named = failure.reason === "refused" &&
		(failure.code === "agent_manager_steer_pending" || failure.code === "agent_manager_start_gone");
	let reason: string;
	if (named) {
		const { workerName: worker, parentName: agent, workerId, parentId } = failure.details ?? {};
		const gone = failure.code === "agent_manager_start_gone";
		if (typeof worker !== "string" || !worker.trim() || worker === workerId) {
			reason = t("agents.manager.refusal.other");
		} else if (typeof agent === "string" && agent.trim() && agent !== parentId) {
			const key = gone ? "agents.manager.refusal.startGone" : "agents.manager.refusal.steerPending";
			reason = t(key, { worker, agent });
		} else {
			reason = gone
				? t("agents.manager.refusal.startGoneWithoutParent", { worker })
				: t("agents.manager.refusal.other");
		}
	} else {
		reason = t(failure.reason === "backend_outdated"
			? "agents.manager.backendOutdated"
			: (REFUSAL_REASONS[failure.code] ?? "agents.manager.refusal.other"));
	}
	if (failure.agentIds.length > 1)
		return t("agents.manager.moveManyFailed", { n: failure.agentIds.length, reason });
	return named ? reason : t("agents.manager.moveFailed", { reason });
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
