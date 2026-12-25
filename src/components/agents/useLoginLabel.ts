import { useCallback } from "react";
import {
	agentLoginBackendProfileId,
	loginLabel,
} from "@/lib/agents/agentAccountChoices";
import { useKnownBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { useStore } from "@/store";
import type { AccountProfile, Agent } from "@/types";

const NONE: readonly AccountProfile[] = [];

/** Names a login where `agent` runs by its label, as the agent's account
 * control names it (`loginLabel`): this computer's accounts, or the logins
 * of the remote backend it runs on once this window has read them. It starts
 * no read itself, so a list row or a hover card can hold it. A reader with
 * no agent holds nothing of the store. */
export function useLoginLabel(
	agent: Agent | undefined,
): (referenceId: string) => string {
	const project = useStore((state) =>
		agent
			? state.projects.find((each) => each.id === agent.projectId)
			: undefined,
	);
	const backend = agent && agentLoginBackendProfileId(agent, project);
	const provider = agent?.provider;
	const accounts = useStore((state) =>
		agent && !backend ? state.accounts : NONE,
	);
	const registry = useKnownBackendLogins(backend, provider);
	return useCallback(
		(referenceId) =>
			provider
				? loginLabel(provider, referenceId, accounts, registry)
				: referenceId,
		[provider, accounts, registry],
	);
}
