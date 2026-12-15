// How the app names an agent on another backend that a message is from
// (#1799): by its Run name there, else a short form of its ID, on this
// computer's profile of that backend. Only an app shows these: what an agent
// reads names the backend alone. A relayed sender, on the backend it is
// delivered on, is a claim, which shows as one.

import { t } from "@/lib/i18n";
import type { InboxWakeRemoteSenderV1 } from "@/lib/ipc/inboxWakeReceipt";

/** IDs up to this long show whole; a longer one shows its start. */
const WHOLE_ID = 16;
const SHORT_ID = 12;

/** An agent ID short enough to read, when the agent has no name. */
export function shortRemoteAgentId(agentId: string): string {
	return agentId.length <= WHOLE_ID
		? agentId
		: `${agentId.slice(0, SHORT_ID)}…`;
}

/** The agent itself: its Run name there, else a short form of its ID. */
export function remoteAgentName(remote: InboxWakeRemoteSenderV1): string {
	return remote.name ?? shortRemoteAgentId(remote.agentId);
}

/** "claude-3 on build-box". */
export function remoteSenderName(remote: InboxWakeRemoteSenderV1): string {
	return t("agents.chat.inbox.remoteSender", {
		agent: remoteAgentName(remote),
		backend: remote.profileId,
	});
}

/** What an agent on another backend wrote, from the message this computer's
 * backend framed for its agent: the last quote in it, unquoted, and whether
 * the message ends with it, as a message or a relay does; a child Run's
 * result quotes its answer and then says how to read the rest. The frame's
 * own words, which name the sender by ID, are for the agent. Undefined when
 * nothing is quoted. */
export function remoteQuote(
	framed: string,
): { readonly text: string; readonly ends: boolean } | undefined {
	const lines = framed.replace(/\n+$/u, "").split("\n");
	let end = lines.length;
	while (end > 0 && !lines[end - 1].startsWith(">")) end -= 1;
	if (end === 0) return undefined;
	let start = end;
	while (start > 0 && lines[start - 1].startsWith(">")) start -= 1;
	return {
		text: lines
			.slice(start, end)
			.map((line) => line.replace(/^> ?/u, ""))
			.join("\n")
			.trim(),
		ends: end === lines.length,
	};
}
