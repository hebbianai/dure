import { type ComponentType, type ReactNode, useEffect, useRef, useState } from "react";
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
	const { id } = agent;
	const profileId = useAgentRecoveryBackendProfileId(id);
	const latest = useRef(agent);
	latest.current = agent;
	const [answer, setAnswer] = useState<{ id: string; profileId: string; value?: T }>();
	useEffect(() => {
		if (!profileId) return;
		let current = true;
		const done = (value?: T) => {
			if (current) setAnswer({ id, profileId, value });
		};
		void get(profileId, latest.current).then(done, () => done());
		return () => {
			current = false;
		};
	}, [id, profileId, get]);
	const read = answer?.id === id && answer.profileId === profileId
		? answer.value
		: "reading" as const;
	return { profileId, read };
}
