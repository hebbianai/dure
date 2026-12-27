import { useContext, useMemo, useState } from "react";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { providerLoginCmd } from "@/lib/agents/providers";
import { noteProviderSignedIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { LaunchAccountNotice } from "@/lib/work/launchAccountNotice";
import type { AccountProfile, Agent } from "@/types";

interface WorkAccountProps {
	agent: Agent;
	model?: string | null;
	suggestion?: LaunchAccountNotice["suggestion"];
}

/** Only a host without a backend needs its pane's sign-in terminal. */
export function WorkAccount({ agent, model, suggestion }: WorkAccountProps) {
	const signsInOnItsHost =
		isHmuxPaneBinding(agent.runtimeBinding) &&
		agent.runtimeBinding.source === "ssh" &&
		!agentManagerBackendProfileId(agent);
	if (signsInOnItsHost) return suggestion ? null : <AccountName agent={agent} />;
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
	const profile = agentManagerBackendProfileId(agent);
	const [transitioning, setTransitioning] = useState(false);
	const moves = useMemo(() => agentCredentialPort(agent.id, profile), [agent.id, profile]);
	// The account a failed switch was moving to signs in beside the
	// conversation, not in a Space (#4173).
	const openSignIn = useContext(WorkSignInPlace);
	const port = {
		...moves,
		...(openSignIn && {
			signIn: (account: AccountProfile) => void openSignIn({
				action: { kind: "command", command: providerLoginCmd(agent.provider, account) },
				label: signInTitle(agent.provider, account.name),
				onSignedIn: () => noteProviderSignedIn(agent.provider, account),
			}),
		}),
	};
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
				<AgentCredentialSwitcher {...account.switcher} model={model} variant="value" suggestion={suggestion} />
			)}
			{account.dialog}
		</>
	);
}
