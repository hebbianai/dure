import { useContext } from "react";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useWorkSignIn, type WorkSignIn } from "@/components/work/useWorkSignIn";
import { WorkSignInSide } from "@/components/work/WorkConversationArea";
import { agentSignIn } from "@/lib/agents/chat/agentSignIn";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Signs the login `agent` runs on in again, beside its conversation in Work
 * (#4173). Undefined where Work has no place for it or can't tell which login
 * that is. */
export function useWorkAgentSignIn(agent: Agent): WorkSignIn | undefined {
	const side = useContext(WorkSignInSide);
	const accounts = useStore((state) => state.accounts);
	const project = useStore((state) =>
		state.projects.find(({ id }) => id === agent.projectId),
	);
	const host = useStore((state) =>
		project?.kind === "ssh"
			? state.sshHosts.find(({ id }) => id === project.sshHostId)
			: undefined,
	);
	const logins = useAgentAccountChoices(agent, { accounts, project }, false);
	const target = agentSignIn(agent, logins, project?.kind === "ssh" ? { host } : undefined);
	const signIn = useWorkSignIn(target, () => target);
	return side && (target || signIn.panel) ? signIn : undefined;
}
