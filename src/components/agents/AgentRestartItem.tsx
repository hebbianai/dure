import { RotateCw, Undo2 } from "lucide-react";
import { type ComponentType, type ReactNode, useSyncExternalStore } from "react";
import { useAgentUpdateReleases } from "@/components/agents/useAgentUpdate";
import { agentRestart, isPending } from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	addAgentUpdate,
	agentUpdateRowInHand,
	cancelAgentRestart,
	getAgentUpdateRun,
	subscribeAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateRowText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** An agent menu's Restart: hands the agent to the Update agents run, which
 * restarts it between turns, and "Don't restart" while it still waits. Not
 * shown for an agent that isn't running, which Resume starts, nor while
 * another change restarts it or no restart reaches its backend. Mount it in
 * the menu's content, which Radix mounts only while the menu is open. */
export function AgentRestartItem({
	agent,
	Item,
}: {
	agent: Agent;
	Item: ComponentType<{ onSelect: () => void; children: ReactNode }>;
}) {
	const releases = useAgentUpdateReleases();
	const project = useStore((state) =>
		state.projects.find((one) => one.id === agent.projectId),
	);
	const ended = useStore((state) => state.agentActivity[agent.id] === "exited");
	const row = useSyncExternalStore(subscribeAgentUpdateRun, () =>
		agentUpdateRowInHand(agent.id),
	);
	if (row) {
		return row.restart && isPending(row.state) ? (
			<Item onSelect={() => cancelAgentRestart(agent.id)}>
				<Undo2 /> {t("agents.restart.cancel")}
			</Item>
		) : null;
	}
	const candidate = ended ? undefined : agentRestart(agent, project, releases);
	if (!candidate) return null;
	const restart = () => {
		const state = addAgentUpdate(candidate, agentUpdateBackend);
		const { rows, stoppedAt } = getAgentUpdateRun();
		const stopped = rows.find((one) => one.agentId === stoppedAt);
		showToast(
			stopped
				? t("agents.update.stoppedLine", { name: stopped.name })
				: state.kind === "waiting"
					? agentUpdateRowText(state, {
							from: candidate.fromVersion,
							to: candidate.toVersion,
						})
					: t("agents.update.betweenTurns"),
		);
	};
	return (
		<Item onSelect={restart}>
			<RotateCw /> {t("agents.restart.action")}
		</Item>
	);
}
