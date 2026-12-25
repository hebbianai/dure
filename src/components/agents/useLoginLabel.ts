import { useCallback } from "react";
import {
	agentLoginBackendProfileId,
	loginLabel,
} from "@/lib/agents/agentAccountChoices";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { useStore } from "@/store";
import type { AccountProfile, Agent } from "@/types";

const NONE: readonly AccountProfile[] = [];

/** Names a login where `agent` runs by its label (`loginLabel`): from this
 * computer's accounts, or from the logins of the remote backend it runs on.
 * Those are read once for the window, the read its account menus share, and
 * never observed from here. A reader with no agent holds nothing of the
 * store and reads nothing. */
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
	const { registry } = useBackendLogins(backend, provider, {
		open: false,
		observe: false,
	});
	return useCallback(
		(referenceId) =>
			provider
				? loginLabel(provider, referenceId, accounts, registry)
				: referenceId,
		[provider, accounts, registry],
	);
}
