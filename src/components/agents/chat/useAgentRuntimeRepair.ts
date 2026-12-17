import { useCallback, useEffect, useState } from "react";
import type { AgentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import {
	type ActionErrorPresentation,
	presentActionError,
	presentBackendRefusal,
} from "@/lib/agents/chat/actionErrorPresentation";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

export interface AgentRuntimeRepairView {
	readonly repair: AgentRuntimeRepair;
	/** A Resume is running. */
	readonly resuming: boolean;
	/** Why the last Resume did not restart the Agent. */
	readonly failure?: ActionErrorPresentation;
	resume(): Promise<void>;
}

/** The Agent's runtime change parked for repair, if one is, and its Resume,
 * which restarts the Agent as it was before that change. */
export function useAgentRuntimeRepair(
	agentId: string,
): AgentRuntimeRepairView | undefined {
	const repair = useStore((state) => state.agentRuntimeRepair[agentId]);
	const [resuming, setResuming] = useState(false);
	const [failure, setFailure] = useState<ActionErrorPresentation>();
	useEffect(() => {
		if (!repair) setFailure(undefined);
	}, [repair]);
	const resume = useCallback(async () => {
		if (!repair) return;
		setResuming(true);
		setFailure(undefined);
		try {
			// Loaded on use, so every surface's composer does not carry the
			// runtime transition machinery the pane already holds.
			const { resumeAgentRuntimeRepair } = await import(
				"@/lib/agents/agentRuntimeTransitionAction"
			);
			await resumeAgentRuntimeRepair(agentId, repair);
		} catch (error) {
			setFailure(
				error instanceof DureBackendRequestError
					? presentBackendRefusal(error)
					: presentActionError(agentChatErrorMessage(error)),
			);
		} finally {
			setResuming(false);
		}
	}, [agentId, repair]);
	return repair && { repair, resuming, failure, resume };
}
