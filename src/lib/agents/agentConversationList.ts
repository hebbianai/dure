import { conversationHistoryCredentialProfile } from "@/lib/agents/agentConversationHistory";
import {
	type Conversation,
	hostToOpts,
	listConversations,
	sshListConversations,
} from "@/lib/ipc";
import type { AccountProfile, Agent, Project, SshHostConfig } from "@/types";

/** The conversations of an Agent's folder and account, read where it runs. */
export async function listAgentConversations({
	agent,
	accounts,
	project,
	sshHosts,
}: {
	agent: Agent;
	accounts: readonly AccountProfile[];
	project: Project | undefined;
	sshHosts: readonly SshHostConfig[];
}): Promise<Conversation[]> {
	const remote =
		project?.kind === "ssh" || agent.runtimeBinding?.source === "ssh";
	const credentialProfile = conversationHistoryCredentialProfile({
		agent,
		accounts,
		remote,
	});
	if (!remote) {
		return listConversations(
			agent.worktreePath,
			agent.provider,
			credentialProfile,
		);
	}
	const host = sshHosts.find(({ id }) => id === project?.sshHostId);
	return host
		? sshListConversations({
				connectOpts: hostToOpts(host),
				cwd: agent.worktreePath,
				provider: agent.provider,
				credentialProfile,
			})
		: [];
}
