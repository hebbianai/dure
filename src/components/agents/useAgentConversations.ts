import {
	useRuntimeOwnedRequest,
	useRuntimeOwnedValue,
} from "@/components/agents/useRuntimeOwnedValue";
import { listAgentConversations } from "@/lib/agents/agentConversationList";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { Conversation } from "@/lib/ipc";

/** An Agent's conversations for its history, read as it opens. A read belongs
 * to the runtime it was made for, and only the newest one counts. */
export function useAgentConversations({
	onFailure,
	...source
}: Parameters<typeof listAgentConversations>[0] & {
	/** The read failed; undefined as a new one starts. */
	onFailure(error: unknown): void;
}): { readonly conversations: Conversation[] | null; load(): Promise<void> } {
	const ownerKey = agentRuntimePresentationOwnerKey(source.agent);
	const [conversations, setConversations] = useRuntimeOwnedValue<
		Conversation[] | null
	>(ownerKey);
	const begin = useRuntimeOwnedRequest(ownerKey);
	const load = async () => {
		const isCurrent = begin();
		onFailure(undefined);
		setConversations(null);
		try {
			const read = await listAgentConversations(source);
			if (isCurrent()) setConversations(read);
		} catch (error) {
			if (!isCurrent()) return;
			setConversations([]);
			onFailure(error);
		}
	};
	return { conversations: conversations ?? null, load };
}
