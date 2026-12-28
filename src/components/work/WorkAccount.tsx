import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { LaunchAccountNotice } from "@/lib/work/launchAccountNotice";
import type { Agent } from "@/types";

interface WorkAccountProps {
	agent: Agent;
	model?: string | null;
	suggestion?: LaunchAccountNotice["suggestion"];
}

/** Only a host without a backend needs its pane's sign-in terminal: Work
 * can't change such an agent's account. */
export function signsInOnItsHost(agent: Agent): boolean {
	return (
		isHmuxPaneBinding(agent.runtimeBinding) &&
		agent.runtimeBinding.source === "ssh" &&
		!agentManagerBackendProfileId(agent)
	);
}

export function WorkAccount({ agent, model, suggestion }: WorkAccountProps) {
	if (signsInOnItsHost(agent)) return suggestion ? null : <AccountName agent={agent} />;
	if (suggestion) return <StartAccountSwitch agent={agent} suggestion={suggestion} />;
	return <AccountSwitch agent={agent} model={model} />;
}

/** The start notice has no About panel to supply the agent's current model. */
function StartAccountSwitch({ agent, suggestion }: WorkAccountProps) {
	const { launch } = useWorkLaunchSelection(agent);
	return <AccountSwitch agent={agent} suggestion={suggestion} model={launch?.loaded ? launch.model : null} />;
}

function AccountName({ agent }: { agent: Agent }) {
	return useAgentAccountName(agent) ?? t("common.default");
}

function AccountSwitch({ agent, model, suggestion }: WorkAccountProps) {
	const account = useWorkAccountSwitch(agent);
	if (!account.switcher) return suggestion ? null : <AccountName agent={agent} />;
	return (
		<>
			{account.confirmation ?? (
				<AgentCredentialSwitcher {...account.switcher} model={model} variant="value" suggestion={suggestion} />
			)}
			{account.dialog}
		</>
	);
}
