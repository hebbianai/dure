import { useShallow } from "zustand/react/shallow";
import {
	type ChatAttachmentTarget,
	chatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Where this Agent's Chat attachments go, kept the same object while that
 * place stays the same. */
export function useChatAttachmentTarget(
	agent: Pick<Agent, "runtimeBinding" | "projectId">,
): ChatAttachmentTarget {
	return useStore(
		useShallow((state) =>
			chatAttachmentTarget(agent, state.projects, state.sshHosts),
		),
	);
}
