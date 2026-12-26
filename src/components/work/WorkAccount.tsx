import { useMemo, useRef, useState } from "react";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useWorkSignIn } from "@/components/work/useWorkSignIn";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { providerLoginCmd } from "@/lib/agents/providers";
import { noteProviderSignedIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { LaunchAccountNotice } from "@/lib/work/launchAccountNotice";
import type { AccountProfile, Agent } from "@/types";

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
	const moves = useMemo(() => agentCredentialPort(agent.id, profile), [agent.id, profile]);
	// The account a failed switch was moving to signs in beside the
	// conversation, not in a Space (#4173).
	const signIn = useWorkSignIn();
	const signingIn = useRef<AccountProfile>(undefined);
	const port = {
		...moves,
		signIn: (account: AccountProfile) => {
			signingIn.current = account;
			void signIn.open({
				action: { kind: "command", command: providerLoginCmd(agent.provider, account) },
				label: t("common.loginWithName", { name: account.name }),
			});
		},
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
				<AgentCredentialSwitcher {...account.switcher} variant="value" suggestion={suggestion} />
			)}
			{account.dialog}
			<WorkSignInPanel
				signIn={signIn}
				onSignedIn={() => {
					noteProviderSignedIn(agent.provider, signingIn.current);
					signIn.close();
				}}
			/>
		</>
	);
}
