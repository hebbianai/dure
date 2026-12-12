import { useEffect, useState } from "react";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useSenderAgentNames } from "@/components/agents/useSenderAgentNames";
import { nativeAgentPromptBackendProfileId } from "@/lib/agents/chat/nativeAgentChat";
import {
	type InboxWakePresentation,
	presentInboxWake,
} from "@/lib/interactions/inboxWakePresentation";
import {
	type InboxWakeV1,
	inboxWakeReads,
} from "@/lib/interactions/inboxWakeReads";
import type { InboxWakeReceiptV1 } from "@/lib/ipc/inboxWakeReceipt";

/** What an inbox wake told `agentId` about, read from the Agent's backend
 * when its row shows. Until the answer, and when there is none (an older
 * backend, or one that no longer has the message), it names no messages. */
export function useInboxWake(
	agentId: string,
	{ reference, messages }: InboxWakeV1,
): InboxWakePresentation {
	const agent = useIndexedAgent(agentId);
	const profileId = agent ? nativeAgentPromptBackendProfileId(agent) : "local";
	const [receipt, setReceipt] = useState<InboxWakeReceiptV1 | undefined>(() =>
		inboxWakeReads.known(profileId, { reference, messages }),
	);
	useEffect(() => {
		let shown = true;
		inboxWakeReads.read(profileId, { reference, messages }).then(
			(read) => {
				if (shown) setReceipt(read);
			},
			() => {
				if (shown) setReceipt(undefined);
			},
		);
		return () => {
			shown = false;
		};
	}, [profileId, reference, messages]);
	const agentName = useSenderAgentNames(receipt?.messages);
	return presentInboxWake({ reference, messages }, receipt, agentName);
}
