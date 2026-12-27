import { codexSignInHome } from "@/lib/agents/providers";
import { useContext } from "react";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { useWorkAgentLogin } from "@/components/work/useWorkNeedsSignIn";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentSignIn } from "@/lib/agents/chat/agentSignIn";
import { noteLoginSignedIn } from "@/lib/agents/loginIdentity";
import { noteProviderSignedIn } from "@/lib/agents/providerSignIn";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Signs the login `agent` runs on in again, beside its conversation in Work
 * (#4173). Undefined where Work has no place for it or can't tell which login
 * that is. */
export function useWorkAgentSignIn(agent: Agent) {
	const place = useContext(WorkSignInPlace);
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
	const login = useWorkAgentLogin(agent);
	const target = agentSignIn(agent, logins, project?.kind === "ssh" ? { host } : undefined);
	if (!place || !target) return undefined;
	const onSignedIn = () => {
		if (login?.server) noteLoginSignedIn(login);
		else if (project?.kind !== "ssh" && !logins.backend) noteProviderSignedIn(agent.provider, logins.localAccount(agentCredentialReferenceId(agent)));
	};
	const codexHome = target.action.kind === "command" && login && !login.server
		? codexSignInHome(login.provider, login.dir) : undefined;
	return { label: target.label, codexHome, open: () => place({ ...target, onSignedIn }) };
}
