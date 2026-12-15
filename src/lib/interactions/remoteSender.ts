// How the app names an agent on another backend that a message is from
// (#1799): by its Run name there, else a short form of its ID, on this
// computer's profile of that backend. Only an app shows these: what an agent
// reads names the backend alone. A relayed sender, on the backend it is
// delivered on, is a claim, which shows as one.

import { t } from "@/lib/i18n";
import { remoteAgentName } from "@/lib/interactions/framedMessage";
import type { InboxWakeRemoteSenderV1 } from "@/lib/ipc/inboxWakeReceipt";

/** "claude-3 on build-box". */
export function remoteSenderName(remote: InboxWakeRemoteSenderV1): string {
	return t("agents.chat.inbox.remoteSender", {
		agent: remoteAgentName(remote),
		backend: remote.profileId,
	});
}
