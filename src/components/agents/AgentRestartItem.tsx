import { RotateCw, Undo2 } from "lucide-react";
import type { ComponentType, ReactNode } from "react";
import { useAgentRestart } from "@/components/agents/useAgentUpdate";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate, getAgentUpdateRun } from "@/lib/agents/agentUpdateRun";
import { agentUpdateRowText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";
import type { Agent } from "@/types";

/** Hands `candidate` to the run, and says what it waits for. */
function restartAgent(candidate: AgentUpdateCandidate): void {
	const handed = addAgentUpdate(candidate, agentUpdateBackend);
	const { rows, stoppedAt } = getAgentUpdateRun();
	const stopped = rows.find((row) => row.agentId === stoppedAt);
	if (stopped) {
		showToast(t("agents.update.stoppedLine", { name: stopped.name }));
		return;
	}
	showToast(
		handed.kind === "waiting"
			? agentUpdateRowText(handed, {
					from: candidate.fromVersion,
					to: candidate.toVersion,
				})
			: t("agents.update.betweenTurns"),
	);
}

/** An agent menu's Restart, and "Don't restart" while it still waits. Mount
 * it in the menu's content, which Radix mounts only while the menu is open. */
export function AgentRestartItem({
	agent,
	Item,
}: {
	agent: Agent;
	Item: ComponentType<{ onSelect: () => void; children: ReactNode }>;
}) {
	const { restart, cancel } = useAgentRestart(agent);
	if (cancel) {
		return (
			<Item onSelect={cancel}>
				<Undo2 /> {t("agents.restart.cancel")}
			</Item>
		);
	}
	return restart ? (
		<Item onSelect={() => restartAgent(restart)}>
			<RotateCw /> {t("agents.restart.action")}
		</Item>
	) : null;
}
