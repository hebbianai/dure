import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { chatSignIn, chatSignInLabel, signInTitle } from "@/lib/agents/chat/chatSignIn";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Agent, SshHostConfig } from "@/types";

/** What names an agent's login: the choices of its account control. */
interface AgentLogins {
	current(id: string | undefined): AccountChoice | undefined;
	localAccount(id: string | undefined): AccountProfile | undefined;
	readonly backend?: {
		readonly profileId: string;
		loginDirectory(id: string | undefined): string | undefined;
	};
}

/** Signs the login an agent runs on in again, as its Chat pane and Work both
 * offer it; undefined where it can't be told which login that is. */
export function agentSignIn(
	agent: Agent,
	logins: AgentLogins,
	/** Set for an agent in a project of an SSH Host. */
	remote?: { readonly host: SshHostConfig | undefined },
) {
	const referenceId = agentCredentialReferenceId(agent);
	const { backend } = logins;
	const action = chatSignIn({
		provider: agent.provider,
		referenceId,
		localAccount: logins.localAccount(referenceId),
		// A Chat without a folder has no project, only the backend it runs on.
		...((remote || backend) && {
			remote: {
				host: remote?.host,
				backendProfileId: backend?.profileId,
				loginDirectory: backend?.loginDirectory(referenceId),
			},
		}),
	});
	if (!action) return undefined;
	const { provider } = agent;
	const account = logins.current(referenceId);
	const server = remote?.host?.name ?? backend?.profileId;
	return {
		action,
		label: chatSignInLabel(provider, account, server),
		title: signInTitle(provider, account?.name, server),
		...(action.kind === "backend" && backend && server && {
			login: { profileId: backend.profileId, provider, server, account: account?.name ?? action.directory },
		}),
	};
}
