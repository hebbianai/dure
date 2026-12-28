import { RotateCw, Undo2 } from "lucide-react";
import type { ComponentType, ReactNode } from "react";
import { useAgentRestart } from "@/components/agents/useAgentUpdate";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { sayRestartAsked } from "@/lib/agents/agentRestartToast";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate, getAgentUpdateRun } from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

/** Hands `candidate` to the run, and says what it waits for. */
function restartAgent(candidate: AgentUpdateCandidate): void {
	const handed = addAgentUpdate(candidate, agentUpdateBackend);
	const { rows, stoppedAt } = getAgentUpdateRun();
	const stopped = rows.find((row) => row.agentId === stoppedAt);
	sayRestartAsked(candidate, handed, stopped?.name);
}

/** An agent menu's Restart, and "Don't restart" while it still waits. Mount
 * it in the menu's content, which Radix mounts only while the menu is open. */
export function AgentRestartItem({
	agent,
	Item,
}: {
	agent: Agent;
	Item: ComponentType<{ onSelect: () => void; disabled?: boolean; children: ReactNode }>;
}) {
	const { restart, cancel } = useAgentRestart(agent);
	const finish = useFinishAgentRestart(agent);
	if (cancel && !finish) {
		return (
			<Item onSelect={cancel}>
				<Undo2 /> {t("agents.restart.cancel")}
			</Item>
		);
	}
	if (finish && !finish.action) return null;
	const onSelect = finish?.finish ?? (restart && (() => restartAgent(restart)));
	return onSelect ? (
		<Item onSelect={onSelect} disabled={finish?.busy}>
			<RotateCw /> {finish?.action ?? t("agents.restart.action")}
		</Item>
	) : null;
}
