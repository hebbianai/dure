import { useMemo, useState } from "react";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { LaunchAccountNotice } from "@/lib/work/launchAccountNotice";
import type { Agent } from "@/types";

interface WorkAccountProps {
	agent: Agent;
	suggestion?: LaunchAccountNotice["suggestion"];
}

/** Only a host without a backend needs its pane's sign-in terminal. */
export function WorkAccount({ agent, suggestion }: WorkAccountProps) {
	const signsInOnItsHost =
		isHmuxPaneBinding(agent.runtimeBinding) &&
		agent.runtimeBinding.source === "ssh" &&
		!agentManagerBackendProfileId(agent);
	return signsInOnItsHost ? (
		suggestion ? null : <AccountName agent={agent} />
	) : (
		<AccountSwitch agent={agent} suggestion={suggestion} />
	);
}

function AccountName({ agent }: { agent: Agent }) {
	return useAgentAccountName(agent) ?? t("common.default");
}

function AccountSwitch({ agent, suggestion }: WorkAccountProps) {
	const profile = agentManagerBackendProfileId(agent);
	const [transitioning, setTransitioning] = useState(false);
	const port = useMemo(() => agentCredentialPort(agent.id, profile), [agent.id, profile]);
	const account = useAgentAccountSwitch({
		agent,
		binding: isHmuxPaneBinding(agent.runtimeBinding)
			? agent.runtimeBinding
			: undefined,
		port,
		transitioning,
		setTransitioning,
	});
	if (!account.switcher) return suggestion ? null : <AccountName agent={agent} />;
	return (
		<>
			{account.confirmation ?? (
				<AgentCredentialSwitcher {...account.switcher} variant="value" suggestion={suggestion} />
			)}
			{account.dialog}
		</>
	);
}
