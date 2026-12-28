import { GitPullRequest } from "lucide-react";
import { type AgentMenuChoiceProps, useAgentMenuChoice } from "@/components/agents/useAgentMenuChoice";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import { createAgentFollowChecksClient } from "@/lib/ipc/dureAgentFollowChecks";
import { showErrorToast, showToast } from "@/lib/toast";
import type { Agent } from "@/types";

const readChoice = (profileId: string, agent: Agent) =>
	createAgentFollowChecksClient(profileId).get(agent);

export function AgentFollowChecksItem(props: AgentMenuChoiceProps) {
	const { branch } = props.agent;
	if (!branch || branch === "(detached)") return null;
	return <FollowChecksChoice {...props} />;
}

function FollowChecksChoice({ agent, Item }: AgentMenuChoiceProps) {
	const { profileId, read } = useAgentMenuChoice(agent, readChoice);
	if (!profileId || !read) return null;
	const following = read !== "reading" && read.followChecks;
	return (
		<Item
			disabled={read === "reading"}
			onSelect={async () => {
				if (read === "reading") return;
				const name = agentDisplayName(agent);
				try {
					await createAgentFollowChecksClient(profileId).set(agent, !following, read.routeAuthority);
					if (!following) showToast(t("agents.followChecks.enabled", { name }));
				} catch {
					showErrorToast(t("agents.followChecks.failed", { name }));
				}
			}}
		>
			<GitPullRequest />
			<span className="whitespace-normal [overflow-wrap:anywhere]">
				{t(following ? "agents.followChecks.off" : "agents.followChecks.on")}
			</span>
		</Item>
	);
}
