import { useContext, useMemo, useState } from "react";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { providerLoginCmd } from "@/lib/agents/providers";
import { noteProviderSignedIn } from "@/lib/agents/providerSignIn";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { AccountProfile, Agent } from "@/types";

/** The account switch of `agent` where Work draws it: About, the start notice
 * and the card of a failed turn. `failedAtMs` is when the turn failed that the
 * switch answers, so that the agent's pane doesn't offer to answer it again; without it
 * the switch answers the failure an earlier press didn't. */
export function useWorkAccountSwitch(agent: Agent, failedAtMs?: number) {
	const profile = agentManagerBackendProfileId(agent);
	const [transitioning, setTransitioning] = useState(false);
	const moves = useMemo(() => agentCredentialPort(agent.id, profile), [agent.id, profile]);
	// The account a failed switch was moving to signs in beside the
	// conversation, not in a Space (#4173).
	const openSignIn = useContext(WorkSignInPlace);
	const account = useAgentAccountSwitch({
		agent,
		binding: isHmuxPaneBinding(agent.runtimeBinding)
			? agent.runtimeBinding
			: undefined,
		port: {
			...moves,
			switch: (...move: Parameters<typeof moves.switch>) => {
				const [credentialId, options] = move;
				// Where it takes the agent, so that its arrival answers the failure
				// when its own answer can't; keeping this login takes it nowhere.
				const target =
					credentialId !== null && !options?.keepCurrentLogin
						? { provider: agent.provider, credentialId }
						: undefined;
				return usageLimitHandoffState.settleBy(
					failedAtMs === undefined
						? usageLimitHandoffState.beginAgain(agent.id, target)
						: usageLimitHandoffState.begin(agent.id, failedAtMs, target),
					() => moves.switch(...move),
					options?.stopAtRevision !== undefined,
				);
			},
			...(openSignIn && {
				signIn: (account: AccountProfile) => void openSignIn({
					action: { kind: "command", command: providerLoginCmd(agent.provider, account) },
					label: signInTitle(agent.provider, account.name),
					onSignedIn: () => noteProviderSignedIn(agent.provider, account),
				}),
			}),
		},
		transitioning,
		setTransitioning,
	});
	return { ...account, transitioning, moves };
}
