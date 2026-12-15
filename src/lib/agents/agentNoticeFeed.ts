// Shows the notices (`dure notify`) this computer's own backend admits, in
// the window that shows the app's alerts, and tells the backend what the
// desktop did with each (#1246 S3 PR 8b). The backend already charged each
// notice to its sender and decided the phones' part, so neither happens here
// again: the desktop shows it as today's message from an agent, under the
// person's switches and mutes.

import { notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import {
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import {
	type DureAgentNoticeEventV1,
	type DureAgentNoticeV1,
	subscribeDureAgentNotices,
} from "@/lib/ipc/dureAgentNotices";
import { agentNoticeReceipt } from "@/lib/ipc/notifications";
import { useStore } from "@/store";

/** This computer's own backend, whose phones this app's hub serves
 * (`dure_phone_hub::host::LOCAL_PROFILE`). */
const LOCAL_PROFILE = "local";

/** The app's agent a notice is from: the one with the backend's agent id,
 * else the one bound to the session the sender's key names. None for a
 * command, or an agent this app does not list. */
export function noticeSenderAgentId(notice: DureAgentNoticeV1): string | null {
	if (!notice.sender) return null;
	const { agents } = useStore.getState();
	const { agentId, key } = notice.sender;
	const byId = agents.find((agent) => agent.id === agentId);
	if (byId) return byId.id;
	// By its session only when exactly one agent has it, as a notice the app
	// admits itself is placed (`presenterAgentIdForSession`).
	const bySession = agents.filter((agent) => agent.sessionId === key);
	return bySession.length === 1 ? bySession[0].id : null;
}

interface ShowNoticeDependencies {
	notify: typeof notifyAgentEvent;
	answer: typeof agentNoticeReceipt;
}

/** Shows one notice and tells the backend what the desktop did with it,
 * under the subscriber the feed named for it. */
export async function showBackendNotice(
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies = {
		notify: notifyAgentEvent,
		answer: agentNoticeReceipt,
	},
): Promise<void> {
	// The app's `message` policy sends nothing to a phone
	// (`NOTIFICATION_POLICY.message.phone`): the backend raised the phones'
	// part already.
	const desktop = await dependencies
		.notify(noticeSenderAgentId(notice), "message", notice.text, {
			eventId: `notify:${notice.id}`,
		})
		.then((receipt) => receipt.desktop)
		.catch(() => ({ status: "failed" as const, reason: "dispatch-failed" }));
	// An answer that does not arrive leaves the backend's wait to end it.
	await dependencies
		.answer({
			notice: notice.id,
			subscriber: notice.subscriber,
			status: desktop.status,
			...("reason" in desktop && desktop.reason
				? { reason: desktop.reason }
				: {}),
		})
		.catch(() => {});
}

/** Follows this computer's own backend's notices while this window shows
 * the app's alerts. */
export function installAgentNoticeFeed(
	subscribe: SubscribeBackendFeed<DureAgentNoticeEventV1> = subscribeDureAgentNotices,
	show: (notice: DureAgentNoticeV1) => Promise<void> = showBackendNotice,
): () => void {
	return installBackendProfileFeedWatch<DureAgentNoticeEventV1>({
		profiles: () => new Set([LOCAL_PROFILE]),
		subscribe,
		apply: (_profileId, event) => {
			if (event.kind === "notice") void show(event);
		},
		// A notice missed while the feed was closed is not sent again.
		withdraw: () => {},
	});
}
