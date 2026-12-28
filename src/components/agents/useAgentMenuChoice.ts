import { type ComponentType, type ReactNode, useEffect, useState } from "react";
import { useAgentRecoveryBackendProfileId } from "@/components/agents/useRecoveryPin";
import type { Agent } from "@/types";

export interface AgentMenuChoiceProps {
	agent: Agent;
	Item: ComponentType<{ disabled?: boolean; onSelect: () => void; children: ReactNode }>;
}

/** Radix mounts the items on open. Ask each time because the CLI can change
 * either choice. An older backend or an unanswered read offers no action. */
export function useAgentMenuChoice<T>(
	agent: Agent,
	get: (profileId: string, agent: Agent) => Promise<T | undefined>,
) {
	const profileId = useAgentRecoveryBackendProfileId(agent.id);
	const [answer, setAnswer] = useState<{ id: string; profileId: string; value?: T }>();
	useEffect(() => {
		if (!profileId) return;
		let current = true;
		const done = (value?: T) => {
			if (current) setAnswer({ id: agent.id, profileId, value });
		};
		void get(profileId, agent).then(done, () => done());
		return () => {
			current = false;
		};
	}, [agent, profileId, get]);
	const read = answer?.id === agent.id && answer.profileId === profileId
		? answer.value
		: "reading" as const;
	return { profileId, read };
}
