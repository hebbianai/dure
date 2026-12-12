import { useEffect, useState } from "react";
import type { AgentRecoveryRead } from "@/lib/agents/accountRecoveryContract";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";

type ReadRecovery = (
	backendProfileId: string,
	agentId: string,
) => Promise<AgentRecoveryRead>;

const readFromBackend: ReadRecovery = (backendProfileId, agentId) =>
	createAccountRecoveryClient(backendProfileId).read(agentId);

/** Why recovery keeps the Agent on its own account, and every account move
 * it made for the Agent, as the Agent's own backend reports them. Read again
 * whenever `revision` changes (the conversation's recovery moved on).
 * Undefined until the first read answers; a read that fails keeps what the
 * last one said, since the backend owns these facts and a pane only shows
 * them. */
export function useAgentRecoveryRead(
	agentId: string,
	backendProfileId: string | undefined,
	revision: string,
	read: ReadRecovery = readFromBackend,
): AgentRecoveryRead | undefined {
	const key = backendProfileId ? `${backendProfileId}\0${agentId}` : undefined;
	const [answer, setAnswer] = useState<{
		readonly key: string;
		readonly recovery: AgentRecoveryRead;
	}>();
	useEffect(() => {
		if (!key || !backendProfileId) return;
		let current = true;
		read(backendProfileId, agentId).then(
			(recovery) => {
				if (current) setAnswer({ key, recovery });
			},
			() => {},
		);
		return () => {
			current = false;
		};
	}, [key, backendProfileId, agentId, revision, read]);
	return answer && answer.key === key ? answer.recovery : undefined;
}
