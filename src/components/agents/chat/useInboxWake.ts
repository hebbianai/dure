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
 * backend, or one that no longer has the message), it names no messages. A
 * row the timeline reuses for another wake never shows the earlier one's. */
export function useInboxWake(
	agentId: string,
	{ reference, messages }: InboxWakeV1,
): InboxWakePresentation {
	const agent = useIndexedAgent(agentId);
	const profileId = agent ? nativeAgentPromptBackendProfileId(agent) : "local";
	const key = JSON.stringify([profileId, reference]);
	const [read, setRead] = useState<{
		key: string;
		receipt: InboxWakeReceiptV1 | undefined;
	}>();
	useEffect(() => {
		let shown = true;
		void inboxWakeReads
			.read(profileId, { reference, messages })
			.then((receipt) => {
				if (shown) setRead({ key, receipt });
			});
		return () => {
			shown = false;
		};
	}, [key, profileId, reference, messages]);
	const receipt =
		read?.key === key
			? read.receipt
			: inboxWakeReads.known(profileId, { reference, messages });
	const agentName = useSenderAgentNames(receipt?.messages);
	return presentInboxWake({ reference, messages }, receipt, agentName);
}
