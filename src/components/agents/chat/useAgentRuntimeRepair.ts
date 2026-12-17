import { useCallback, useEffect, useState } from "react";
import type { ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import {
	type ActionErrorPresentation,
	presentActionError,
	presentBackendRefusal,
} from "@/lib/agents/chat/actionErrorPresentation";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

/** The Agent's runtime change parked for repair, if one is, and its Resume,
 * which restarts the Agent as it was before that change. The Chat pane owns
 * it and mirrors it to the Agent's large window. */
export function useAgentRuntimeRepair(
	agentId: string,
): ChatRuntimeRepairView | undefined {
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
			// Loaded on use, so a composer does not carry the runtime transition
			// machinery until a person asks for it.
			const { resumeAgentRuntimeRepair } = await import(
				"@/lib/agents/agentRuntimeTransitionAction"
			);
			await resumeAgentRuntimeRepair(agentId, repair);
		} catch (error) {
			// A Resume that failed because the change is no longer parked, as
			// when another surface resumed it first, leaves nothing to explain.
			if (useStore.getState().agentRuntimeRepair[agentId])
				setFailure(
					error instanceof DureBackendRequestError
						? presentBackendRefusal(error)
						: presentActionError(agentChatErrorMessage(error)),
				);
		} finally {
			setResuming(false);
		}
	}, [agentId, repair]);
	return (
		repair && {
			providerCode: repair.providerCode,
			resuming,
			...(failure ? { failure } : {}),
			resume: () => void resume(),
		}
	);
}
