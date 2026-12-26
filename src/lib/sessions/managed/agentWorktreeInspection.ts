import { managedAgentWorktreeRecovery } from "@/lib/sessions/managed/managedAgentWorktreeRecovery";
import type { TerminalAttachWorktreeStatus } from "@/lib/terminal/terminalAttachRecovery";
import { useStore } from "@/store";

/** Whether an Agent's saved worktree is still there, before a Resume away
 * from its pane: the reboot recovery and a Work row's Resume (#3407).
 * Advisory: a missing checkout is reported, never recreated here. */
export async function inspectAgentWorktree(
	agentId: string,
): Promise<TerminalAttachWorktreeStatus | undefined> {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	const project = state.projects.find(
		(candidate) => candidate.id === agent?.projectId,
	);
	return agent
		? managedAgentWorktreeRecovery(agent, project)?.inspect()
		: undefined;
}
